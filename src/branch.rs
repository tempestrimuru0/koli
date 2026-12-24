//! `match` e i valori di un `enum`: l'etichetta, i posti che i casi si dividono
//! e il salto al ramo.

use cranelift::codegen::ir::JumpTableData;

use super::*;

/// Oltre questo numero di rami, un `match` su un `enum` salta da una tabella.
const TABLE_ARMS: usize = 4;

impl<'a> Gen<'a, '_> {
    /// Un valore in un posto di tipo `to`: gli scalari di un `enum` si
    /// conservano in posti `i64`, bit per bit.
    fn converted(&mut self, v: Value, to: types::Type) -> Value {
        let from = self.b.func.dfg.value_type(v);
        match (from, to) {
            _ if from == to => v,
            (types::F64, types::I64) | (types::I64, types::F64) => {
                self.b.ins().bitcast(to, MemFlagsData::new(), v)
            }
            (types::I8, types::I64) => self.b.ins().uextend(to, v),
            (types::I64, types::I8) => self.b.ins().ireduce(to, v),
            _ => unreachable!("fra posti e campi solo scalari diversi"),
        }
    }

    /// Come `take`, per un valore che aspetta gli altri pezzi della stessa
    /// struttura.
    pub(super) fn take_held(&mut self, e: &TExpr) -> Vec<Value> {
        let v = self.take(e);
        if let Some(ty) = e.ty.filter(|&t| self.needs_free(t)) {
            self.held.push((v.clone(), ty));
        }
        v
    }

    /// `try e`: il valore, oppure si esce dalla funzione come con `return`.
    pub(super) fn try_value(&mut self, value: &TExpr, out: Option<Type>) -> Vec<Value> {
        let ty = value.ty.expect("tipo");
        let values = self.take(value);
        let there = self.b.create_block();
        let missing = self.b.create_block();
        self.b.set_cold_block(missing);
        self.branch(values[0], there, missing);

        self.b.switch_to_block(missing);
        let error = self.error_slots(ty);
        match self.f.ret {
            // In `main`: l'errore si scrive e il programma finisce.
            None => {
                self.call(self.rt.fail, &[values[error[0]], values[error[1]]]);
                self.b.ins().trap(TrapCode::user(1).expect("codice"));
            }
            Some(ret) => {
                let mut result = self.empty(ret);
                // L'errore passa al chiamante; di `none` non c'è niente da portare.
                for (&from, &to) in error.iter().zip(&self.error_slots(ret)) {
                    result[to] = values[from];
                }
                // Tutto ciò che è costruito a metà, senza toglierlo agli altri percorsi.
                let pending: Vec<(Vec<Value>, Type)> =
                    self.temps.iter().chain(&self.held).cloned().collect();
                for (v, t) in pending.into_iter().rev() {
                    self.release(&v, t);
                }
                self.free_from(0, None);
                self.ret(result);
            }
        }

        self.b.switch_to_block(there);
        let Some(out) = out else {
            return Vec::new();
        };
        let slots = self.held_slots(ty);
        parts(&self.p.structs, out)
            .into_iter()
            .zip(slots)
            .map(|(t, slot)| self.converted(values[slot], t))
            .collect()
    }

    /// I posti del testo dell'errore: nessuno per un `T?`.
    fn error_slots(&self, ty: Type) -> Vec<usize> {
        match ty {
            Type::Struct(s) => self.p.structs[s].cases[0]
                .fields
                .first()
                .map_or_else(Vec::new, |f| f.2.clone()),
            _ => unreachable!("serve un `T?` o un `T!`"),
        }
    }

    /// `Nome.caso(v, ...)`: i posti che il caso non usa restano vuoti.
    pub(super) fn variant(&mut self, case: usize, args: &[TExpr], ty: Type) -> Vec<Value> {
        let Type::Struct(s) = ty else {
            unreachable!("un caso è di un `enum`")
        };
        let slot_types = parts(&self.p.structs, ty);
        let mut values = self.empty(ty);
        values[0] = self.int(case as i64);
        let fields = &self.p.structs[s].cases[case].fields;
        let mark = self.held.len();
        for (arg, (_, _, slots)) in args.iter().zip(fields) {
            let taken = self.take_held(arg);
            for (v, &slot) in taken.into_iter().zip(slots) {
                values[slot] = self.converted(v, slot_types[slot]);
            }
        }
        self.held.truncate(mark);
        values
    }

    /// I posti del valore che c'è in un `T?` o un `T!`.
    fn held_slots(&self, ty: Type) -> Vec<usize> {
        match ty {
            Type::Struct(s) => self.p.structs[s].cases[1]
                .fields
                .first()
                .map_or_else(Vec::new, |f| f.2.clone()),
            _ => unreachable!("serve un `T?` o un `T!`"),
        }
    }

    /// Un `T?` di un valore scalare, dall'etichetta e dal valore.
    pub(super) fn present(&mut self, tag: Value, value: Value, ty: Type) -> Vec<Value> {
        let slots = self.held_slots(ty);
        let slot_types = parts(&self.p.structs, ty);
        let mut values = self.empty(ty);
        values[0] = tag;
        values[slots[0]] = self.converted(value, slot_types[slots[0]]);
        values
    }

    /// `e else v`: il valore che c'è passa a chi lo riceve; altrimenti si
    /// calcola `v`.
    pub(super) fn or_else(&mut self, value: &TExpr, other: &TExpr) -> Vec<Value> {
        let ty = value.ty.expect("tipo");
        let held = other.ty.expect("tipo");
        let values = self.take(value);
        let there = self.b.create_block();
        let missing = self.b.create_block();
        let done = self.b.create_block();
        let out: Vec<types::Type> = parts(&self.p.structs, held);
        let result: Vec<Value> = out
            .iter()
            .map(|&t| self.b.append_block_param(done, t))
            .collect();
        self.branch(values[0], there, missing);

        self.b.switch_to_block(there);
        let slots = self.held_slots(ty);
        let payload: Vec<BlockArg> = out
            .iter()
            .zip(&slots)
            .map(|(&t, &slot)| BlockArg::Value(self.converted(values[slot], t)))
            .collect();
        self.b.ins().jump(done, &payload);

        self.b.switch_to_block(missing);
        // Di un `T!` resta il testo dell'errore.
        if self.needs_free(ty) {
            self.release(&values, ty);
        }
        let mark = self.temps.len();
        let other = self.take(other);
        self.release_temps(mark);
        let other: Vec<BlockArg> = other.into_iter().map(BlockArg::Value).collect();
        self.b.ins().jump(done, &other);

        self.b.switch_to_block(done);
        result
    }

    /// Un campo di un caso, dai posti di `var`.
    pub(super) fn payload(
        &mut self,
        var: usize,
        slots: &[usize],
        take: bool,
        ty: Type,
    ) -> Vec<Value> {
        let mut values = self.use_var(var);
        let out = parts(&self.p.structs, ty)
            .into_iter()
            .zip(slots)
            .map(|(t, &slot)| self.converted(values[slot], t))
            .collect();
        if take {
            // Ceduti: il `match` non li libera con il resto.
            let empty = self.empty(self.f.locals[var]);
            for &slot in slots {
                values[slot] = empty[slot];
            }
            self.def_var(var, &values);
        }
        out
    }

    /// Ritorna `false` se nessun ramo arriva in fondo.
    pub(super) fn match_stmt(&mut self, m: &'a TMatch) -> bool {
        // La variabile di `let x = match` è di chi contiene il `match`.
        if let Some(result) = m.result {
            let ty = self.f.locals[result];
            let empty = self.empty(ty);
            self.def_var(result, &empty);
            if self.needs_free(ty) {
                self.owned.push(result);
            }
        }
        let ty = self.f.locals[m.var];
        let mark = self.temps.len();
        for (var, index) in &m.hoisted {
            let i = self.scalar(index);
            self.def_var(*var, &[i]);
        }
        let value = if m.owns {
            self.take(&m.value)
        } else {
            self.borrow(&m.value)
        };
        self.def_var(m.var, &value);
        self.release_temps(mark);
        // `return`, `break` e `continue` in un ramo lo liberano con gli altri.
        let frees = m.owns && self.needs_free(ty);
        if frees {
            self.owned.push(m.var);
        }

        let blocks: Vec<Block> = m.arms.iter().map(|_| self.b.create_block()).collect();
        let otherwise = m
            .arms
            .iter()
            .position(|a| a.keys.is_empty() && a.texts.is_empty())
            .unwrap_or(m.arms.len() - 1);
        self.dispatch(m, ty, &value, &blocks, otherwise);

        let mut merge = None;
        for (arm, block) in m.arms.iter().zip(blocks) {
            self.b.switch_to_block(block);
            if self.block(&arm.body) {
                let to = *merge.get_or_insert_with(|| self.b.create_block());
                self.jump(to);
            }
        }
        if let Some(to) = merge {
            self.b.switch_to_block(to);
            if frees {
                self.free(m.var);
            }
        }
        if frees {
            self.owned.pop();
        }
        merge.is_some()
    }

    /// Dal blocco corrente al ramo del valore; `otherwise` prende ciò che resta.
    fn dispatch(
        &mut self,
        m: &TMatch,
        ty: Type,
        value: &[Value],
        blocks: &[Block],
        otherwise: usize,
    ) {
        let rest = blocks[otherwise];
        if ty == Type::Str {
            for (i, arm) in m.arms.iter().enumerate() {
                if i == otherwise {
                    continue;
                }
                for text in &arm.texts {
                    let other = self.expr(&TExpr {
                        kind: TKind::Str(text.clone()),
                        ty: Some(Type::Str),
                        pos: m.value.pos,
                        end: m.value.end,
                    });
                    let equal = self.text_equal(value, &other);
                    let next = self.b.create_block();
                    self.branch(equal, blocks[i], next);
                    self.b.switch_to_block(next);
                }
            }
            self.jump(rest);
            return;
        }
        // Un'etichetta, un intero o un `bool`: la prima parola.
        let key = if ty == Type::Scalar(Scalar::Bool) {
            self.b.ins().uextend(types::I64, value[0])
        } else {
            value[0]
        };
        if let Type::Struct(s) = ty {
            if m.arms.len() > TABLE_ARMS {
                // L'etichetta è sempre quella di un caso: la tabella li ha tutti.
                let mut targets = vec![rest; self.p.structs[s].cases.len()];
                for (arm, &block) in m.arms.iter().zip(blocks) {
                    for &k in &arm.keys {
                        targets[k as usize] = block;
                    }
                }
                let calls: Vec<_> = targets
                    .into_iter()
                    .map(|b| self.b.func.dfg.block_call(b, NO_ARGS))
                    .collect();
                let default = self.b.func.dfg.block_call(rest, NO_ARGS);
                let table = self
                    .b
                    .create_jump_table(JumpTableData::new(default, &calls));
                let index = self.b.ins().ireduce(types::I32, key);
                self.b.ins().br_table(index, table);
                return;
            }
        }
        for (i, arm) in m.arms.iter().enumerate() {
            if i == otherwise {
                continue;
            }
            for &k in &arm.keys {
                let equal = self.b.ins().icmp_imm_s(IntCC::Equal, key, k);
                let next = self.b.create_block();
                self.branch(equal, blocks[i], next);
                self.b.switch_to_block(next);
            }
        }
        self.jump(rest);
    }
}
