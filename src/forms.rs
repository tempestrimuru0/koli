//! Codice delle forme brevi: array scritti per elementi, `for x in a`, `print`
//! con più valori e le funzioni di libreria sugli array.

use super::place::Loc;
use super::*;
use crate::builtins;

/// Il tipo di un elemento o di un valore per le funzioni di libreria.
fn kind(t: Type) -> i64 {
    match t {
        Type::Scalar(Scalar::I64) => builtins::I64,
        Type::Scalar(Scalar::F64) => builtins::F64,
        Type::Scalar(Scalar::Bool) => builtins::BOOL,
        Type::Str => builtins::STR,
        Type::Struct(_) | Type::Array(_) => unreachable!("escluso dal controllo dei tipi"),
    }
}

impl<'a> Gen<'a, '_> {
    /// Un valore scalare o una stringa come due parole di 8 byte.
    fn words(&mut self, v: &[Value], t: Type) -> [Value; 2] {
        let word = match t {
            Type::Str => return [v[0], v[1]],
            Type::Scalar(Scalar::Bool) => self.b.ins().uextend(types::I64, v[0]),
            Type::Scalar(Scalar::F64) => {
                self.b.ins().bitcast(types::I64, MemFlagsData::new(), v[0])
            }
            _ => v[0],
        };
        [word, self.int(0)]
    }

    /// `[a, b, c]`: l'array nuovo prende possesso di ogni valore, da sinistra.
    pub(super) fn array_literal(&mut self, items: &[TExpr], e: &TExpr) -> Vec<Value> {
        let ty = e.ty.expect("tipo");
        let size = self.size_of(ty);
        let elem = self.elem_of(ty);
        let len = self.int(items.len() as i64);
        let each = self.int(size);
        let pos = self.int(i64::from(e.pos));
        let data = self.call(self.rt.new, &[len, each, pos])[0];
        let mark = self.held.len();
        // Senza `try` nessuna istruzione in più: il codice resta quello di prima.
        let exits = items.iter().any(TExpr::may_exit);
        for (i, item) in items.iter().enumerate() {
            // Se `try` esce da qui, l'array e gli elementi già scritti si liberano.
            if exits {
                self.held.truncate(mark);
                let done = self.int(i as i64);
                self.held.push((vec![data, done], ty));
            }
            let values = self.take(item);
            let loc = Loc::Memory {
                addr: self.b.ins().iadd_imm_s(data, i as i64 * size),
                element: true,
            };
            self.write(&loc, elem, &values);
        }
        self.held.truncate(mark);
        vec![data, len]
    }

    pub(super) fn for_each(&mut self, each: &'a TForEach) {
        let source = each.source;
        let ty = self.f.locals[source];
        // `for x in split/fields` nuovo: un pezzo per volta, senza l'elenco.
        if let Some(init) = &each.init {
            if let TKind::Builtin(b @ (Builtin::Split | Builtin::Fields), args) = &init.kind {
                if self.shared.opt && each.owns {
                    let split = matches!(b, Builtin::Split);
                    return self.for_pieces(each, args, split, init.pos);
                }
            }
        }
        // Un array o un testo nuovo è del ciclo: si libera dopo, anche con `break`.
        // `return` lo libera con gli altri, `continue` no. Un posto si presta.
        if let Some(init) = &each.init {
            let mark = self.temps.len();
            let v = if each.owns {
                self.take(init)
            } else {
                self.borrow(init)
            };
            self.def_var(source, &v);
            self.release_temps(mark);
            if each.owns {
                self.owned.push(source);
            }
        }
        let view = if ty == Type::Str && self.shared.opt {
            let s = self.use_var(source);
            Some(self.view([s[0], s[1]]))
        } else {
            None
        };
        let len = if ty == Type::Str {
            let s = self.use_var(source);
            self.str_len([s[0], s[1]])
        } else {
            self.use_var(source)[1]
        };
        let i = self.b.declare_var(types::I64);
        let zero = self.int(0);
        self.b.def_var(i, zero);
        let header = self.b.create_block();
        let inside = self.b.create_block();
        let step = self.b.create_block();
        let exit = self.b.create_block();
        self.jump(header);
        self.b.switch_to_block(header);
        let cur = self.b.use_var(i);
        let more = self.b.ins().icmp(IntCC::SignedLessThan, cur, len);
        self.branch(more, inside, exit);
        self.b.switch_to_block(inside);
        // `x` è in prestito: `a` nel corpo non cambia.
        let cur = self.b.use_var(i);
        if let Some(index) = each.index {
            self.def_var(index, &[cur]);
        }
        let from = self.use_var(source);
        let values = if let Some(view) = view {
            // `cur` è sotto la lunghezza.
            vec![self.view_byte(view, cur)]
        } else if ty == Type::Str {
            vec![self.str_byte([from[0], from[1]], cur, each.pos)]
        } else {
            let elem = self.elem_of(ty);
            let at = self.element_addr(from[0], cur, elem);
            self.tag_element(source, at);
            self.load_parts(elem, at)
        };
        self.def_var(each.var, &values);
        if self.loop_body(&each.body, step, exit) {
            self.jump(step);
        }
        self.b.switch_to_block(step);
        let cur = self.b.use_var(i);
        let next = self.b.ins().iadd_imm_s(cur, 1);
        self.b.def_var(i, next);
        self.jump(header);
        self.b.switch_to_block(exit);
        if each.owns {
            self.free(source);
            self.owned.pop();
        }
    }

    /// La sorgente è uno stato di tre `str` (pezzo corrente, testo, separatore),
    /// liberato come l'array che sostituisce; `x` è il primo posto, in prestito.
    fn for_pieces(&mut self, each: &'a TForEach, args: &[TExpr], split: bool, pos: u32) {
        let source = each.source;
        let mark = self.temps.len();
        let s = self.text(&args[0]);
        let data = if split {
            let sep = self.text(&args[1]);
            let pos = self.int(i64::from(pos));
            self.call(self.rt.split_start, &[s[0], s[1], sep[0], sep[1], pos])[0]
        } else {
            let pos = self.int(i64::from(pos));
            self.call(self.rt.fields_start, &[s[0], s[1], pos])[0]
        };
        let three = self.int(3);
        self.def_var(source, &[data, three]);
        self.release_temps(mark);
        self.owned.push(source);
        let next = if split {
            self.rt.split_next
        } else {
            self.rt.fields_next
        };
        let cursor = self.b.declare_var(types::I64);
        let i = self.b.declare_var(types::I64);
        let zero = self.int(0);
        self.b.def_var(cursor, zero);
        self.b.def_var(i, zero);
        let header = self.b.create_block();
        let inside = self.b.create_block();
        let step = self.b.create_block();
        let exit = self.b.create_block();
        self.jump(header);
        self.b.switch_to_block(header);
        let data = self.use_var(source)[0];
        let cur = self.b.use_var(cursor);
        let pos = self.int(i64::from(pos));
        let after = self.call(next, &[data, cur, pos])[0];
        let more = self
            .b
            .ins()
            .icmp_imm_s(IntCC::SignedGreaterThanOrEqual, after, 0);
        self.branch(more, inside, exit);
        self.b.switch_to_block(inside);
        self.b.def_var(cursor, after);
        let cur = self.b.use_var(i);
        if let Some(index) = each.index {
            self.def_var(index, &[cur]);
        }
        let data = self.use_var(source)[0];
        let values = self.load_parts(Type::Str, data);
        self.def_var(each.var, &values);
        if self.loop_body(&each.body, step, exit) {
            self.jump(step);
        }
        self.b.switch_to_block(step);
        let cur = self.b.use_var(i);
        let cur = self.b.ins().iadd_imm_s(cur, 1);
        self.b.def_var(i, cur);
        self.jump(header);
        self.b.switch_to_block(exit);
        self.free(source);
        self.owned.pop();
    }

    pub(super) fn fields(&mut self, args: &[TExpr], pos: u32) -> Vec<Value> {
        let [a, b] = self.text(&args[0]);
        let len = self.slot(1);
        let pos = self.int(i64::from(pos));
        let data = self.call(self.rt.fields, &[a, b, len, pos])[0];
        let len = self
            .b
            .ins()
            .load(types::I64, MemFlagsData::trusted(), len, 0);
        vec![data, len]
    }

    /// `fields` di una variabile che non scappa: lo spazio di `var` è nella pila.
    pub(super) fn fields_into(&mut self, var: usize, args: &[TExpr], pos: u32) -> Vec<Value> {
        let [a, b] = self.text(&args[0]);
        let slot = *self.spaces.entry(var).or_insert_with(|| {
            let bytes = stacked::ROOM as u32 * 16;
            self.b.create_sized_stack_slot(StackSlotData::new(
                StackSlotKind::ExplicitSlot,
                bytes,
                3,
            ))
        });
        let space = self.b.ins().stack_addr(PTR, slot, 0);
        let len = self.slot(1);
        let pos = self.int(i64::from(pos));
        let data = self.call(self.rt.fields_into, &[a, b, space, len, pos])[0];
        let len = self
            .b
            .ins()
            .load(types::I64, MemFlagsData::trusted(), len, 0);
        vec![data, len]
    }

    pub(super) fn join(&mut self, args: &[TExpr], pos: u32) -> Vec<Value> {
        let a = self.borrow(&args[0]);
        let sep = self.text(&args[1]);
        let elem = self.elem_of(args[0].ty.expect("tipo"));
        let kind = self.int(kind(elem));
        let pos = self.int(i64::from(pos));
        self.call_text(self.rt.join, &[a[0], a[1], kind, sep[0], sep[1], pos])
    }

    /// Di una `str` decide il runtime; di un byte bastano pochi conti.
    pub(super) fn all_in(&mut self, args: &[TExpr]) -> Vec<Value> {
        let x = self.borrow(&args[0]);
        let words: Vec<Value> = args[1..].iter().map(|w| self.scalar(w)).collect();
        if args[0].ty == Some(Type::Str) {
            let yes = self.call(
                self.rt.all_in,
                &[x[0], x[1], words[0], words[1], words[2], words[3]],
            )[0];
            return vec![self.b.ins().ireduce(types::I8, yes)];
        }
        let x = x[0];
        // Fuori da 0..256 non c'è: il confronto senza segno esclude i negativi.
        let inside = self.b.ins().icmp_imm_u(IntCC::UnsignedLessThan, x, 256);
        let index = self.b.ins().ushr_imm_u(x, 6);
        let mut word = words[3];
        for (k, &w) in words.iter().enumerate().take(3).rev() {
            let here = self.b.ins().icmp_imm_s(IntCC::Equal, index, k as i64);
            word = self.b.ins().select(here, w, word);
        }
        // Lo scorrimento usa i 6 bit bassi di `x`.
        let shifted = self.b.ins().ushr(word, x);
        let bit = self.b.ins().band_imm_s(shifted, 1);
        let bit = self.b.ins().ireduce(types::I8, bit);
        vec![self.b.ins().band(inside, bit)]
    }

    /// `print(a, b, c)`: prima tutti i valori, poi una sola scrittura.
    pub(super) fn print_many(&mut self, args: &[TExpr]) {
        let each: Vec<Vec<Value>> = args.iter().map(|a| self.borrow(a)).collect();
        let mut list = Vec::with_capacity(3 * args.len());
        for (a, v) in args.iter().zip(&each) {
            let t = a.ty.expect("tipo");
            list.push(self.int(kind(t)));
            list.extend(self.words(v, t));
        }
        let list = self.spill(&list);
        let n = self.int(args.len() as i64);
        self.call(self.rt.print_many, &[list, n]);
    }

    pub(super) fn split(&mut self, args: &[TExpr], pos: u32) -> Vec<Value> {
        let s = self.text(&args[0]);
        let sep = self.text(&args[1]);
        let len = self.slot(1);
        let pos = self.int(i64::from(pos));
        let words = [s[0], s[1], sep[0], sep[1], len, pos];
        let data = self.call(self.rt.split_str, &words)[0];
        let len = self
            .b
            .ins()
            .load(types::I64, MemFlagsData::trusted(), len, 0);
        vec![data, len]
    }

    pub(super) fn push(&mut self, args: &[TExpr], pos: u32) {
        let TKind::Mut(p) = &args[0].kind else {
            unreachable!("`push` vuole un posto")
        };
        let ty = args[0].ty.expect("tipo");
        let (root, indices) = self.indices(p);
        // L'array prende possesso del valore.
        let v = self.take(&args[1]);
        let loc = self.locate(p, root, &indices);
        let a = self.read(&loc, ty);
        let elem = self.elem_of(ty);
        let len = self.b.ins().iadd_imm_s(a[1], 1);
        let data = if self.shared.opt {
            self.push_in_place(a[0], a[1], &v, elem, pos)
        } else {
            self.pushed(a[0], a[1], &v, elem, pos)
        };
        self.write(&loc, ty, &[data, len]);
    }

    /// `koli_push`: accoda `v` e ritorna il blocco, nuovo se è cresciuto.
    fn pushed(&mut self, data: Value, len: Value, v: &[Value], elem: Type, pos: u32) -> Value {
        let value = self.spill(v);
        let size = self.int(elem_size(&self.p.structs, elem));
        let pos = self.int(i64::from(pos));
        self.call(self.rt.push, &[data, len, size, value, pos])[0]
    }

    /// Se nel blocco c'è posto l'elemento si scrive qui, senza chiamate: il runtime
    /// serve solo a farlo crescere.
    fn push_in_place(
        &mut self,
        data: Value,
        len: Value,
        v: &[Value],
        elem: Type,
        pos: u32,
    ) -> Value {
        // La capacità è la parola che precede i dati, in ogni blocco.
        let capacity = self
            .b
            .ins()
            .load(types::I64, MemFlagsData::trusted(), data, -8);
        let room = self.b.ins().icmp(IntCC::SignedLessThan, len, capacity);
        let [fast, full, done] = [(); 3].map(|()| self.b.create_block());
        let new = self.b.append_block_param(done, PTR);
        self.b.set_cold_block(full);
        self.branch(room, fast, full);
        self.b.switch_to_block(fast);
        let addr = self.element_addr(data, len, elem);
        let element = Loc::Memory {
            addr,
            element: true,
        };
        self.write(&element, elem, v);
        self.b.ins().jump(done, &[BlockArg::Value(data)]);
        self.b.switch_to_block(full);
        let grown = self.pushed(data, len, v, elem, pos);
        self.b.ins().jump(done, &[BlockArg::Value(grown)]);
        self.b.switch_to_block(done);
        new
    }

    /// L'elemento tolto passa a chi lo riceve: l'array non lo conta più.
    pub(super) fn pop(&mut self, args: &[TExpr], e: &TExpr) -> Vec<Value> {
        let ty = args[0].ty.expect("tipo");
        let (loc, a) = self.mut_target(&args[0]);
        let empty = self.b.ins().icmp_imm_s(IntCC::Equal, a[1], 0);
        self.trap_if(empty, T_EMPTY, e.pos);
        let len = self.b.ins().iadd_imm_s(a[1], -1);
        self.write(&loc, ty, &[a[0], len]);
        let elem = self.elem_of(ty);
        let addr = self.element_addr(a[0], len, elem);
        self.load_parts(elem, addr)
    }

    pub(super) fn sort(&mut self, args: &[TExpr]) {
        let elem = self.elem_of(args[0].ty.expect("tipo"));
        let (_, a) = self.mut_target(&args[0]);
        let kind = self.int(kind(elem));
        self.call(self.rt.sort, &[a[0], a[1], kind]);
    }

    /// Scambia due elementi: si spostano, senza toccare i conteggi.
    pub(super) fn swap(&mut self, args: &[TExpr], pos: u32) {
        let TKind::Mut(p) = &args[0].kind else {
            unreachable!("`swap` vuole un posto")
        };
        let ty = args[0].ty.expect("tipo");
        let (root, indices) = self.indices(p);
        let i = self.scalar(&args[1]);
        let j = self.scalar(&args[2]);
        let loc = self.locate(p, root, &indices);
        let a = self.read(&loc, ty);
        let elem = self.elem_of(ty);
        let at = |g: &mut Gen<'a, '_>, i: Value, index: &TExpr| {
            let certain = matches!((&p.root, p.steps.is_empty(), &index.kind),
                (Root::Var(v), true, TKind::Var(k)) if g.inside.contains(&(*v, *k)));
            if !certain {
                g.check_index(i, a[1], pos);
            }
            Loc::Memory {
                addr: g.element_addr(a[0], i, elem),
                element: true,
            }
        };
        let first = at(self, i, &args[1]);
        let second = at(self, j, &args[2]);
        let x = self.read(&first, elem);
        let y = self.read(&second, elem);
        self.write(&first, elem, &y);
        self.write(&second, elem, &x);
    }

    /// `index_of(a, v)` e `index_of(s, parte)`: un `i64?`.
    pub(super) fn index_of(&mut self, args: &[TExpr], ty: Type) -> Vec<Value> {
        let t = args[1].ty.expect("tipo");
        let a = self.borrow(&args[0]);
        let v = self.borrow(&args[1]);
        let at = if args[0].ty == Some(Type::Str) {
            self.call(self.rt.find, &[a[0], a[1], v[0], v[1]])[0]
        } else {
            let [value, tail] = self.words(&v, t);
            let kind = self.int(kind(t));
            self.call(self.rt.index_of, &[a[0], a[1], value, tail, kind])[0]
        };
        let found = self
            .b
            .ins()
            .icmp_imm_s(IntCC::SignedGreaterThanOrEqual, at, 0);
        let present = self.b.ins().uextend(types::I64, found);
        let zero = self.int(0);
        let at = self.b.ins().select(found, at, zero);
        self.present(present, at, ty)
    }
}
