//! I posti e il possesso dei valori: dove sta ciò che si legge o si scrive, che
//! cosa va liberato e quando.
//!
//! Ogni lettura di un posto è in prestito: le regole di memoria garantiscono che
//! durante l'istruzione niente di ciò che ha letto cambi o sparisca. Chi conserva
//! un valore prende il suo riferimento; un contenitore si cede o si copia.

use super::*;

/// Elementi di un array piccolo di cui si dice a LLVM il contenuto iniziale.
const MAX_KNOWN: i64 = 8;

/// Dove sta ciò che un posto raggiunge.
pub(super) enum Loc {
    /// I valori di una variabile, a partire da `at`.
    Vars { var: usize, at: usize },
    /// I valori di un temporaneo, o un byte letto da una stringa.
    Values(Vec<Value>),
    /// In memoria. `element`: l'indirizzo è quello di un intero elemento di array.
    Memory { addr: Value, element: bool },
}

impl<'a> Gen<'a, '_> {
    /// Vero per i tipi con qualcosa da rilasciare: stringhe e array.
    pub(super) fn needs_free(&self, t: Type) -> bool {
        matches!(t, Type::Array(_))
            || !str_leaves(&self.p.structs, t).is_empty()
            || !array_leaves(&self.p.structs, t).is_empty()
    }

    /// Un riferimento in più per ogni stringa.
    pub(super) fn retain(&mut self, values: &[Value], ty: Type) {
        for i in str_leaves(&self.p.structs, ty) {
            self.on_block([values[i], values[i + 1]], self.rt.retain);
        }
    }

    fn table(&mut self) -> Value {
        self.shared.constants.types(self.m, &mut self.b)
    }

    /// Libera un array, dati i suoi puntatore e lunghezza.
    fn free_array(&mut self, data: Value, len: Value, id: u32) {
        let table = self.table();
        let id = self.int(i64::from(id));
        self.call(self.rt.free, &[data, len, table, id]);
    }

    /// Rilascia tutto ciò che il valore possiede. Un contenitore ceduto è vuoto
    /// e non ha niente da rilasciare.
    pub(super) fn release(&mut self, values: &[Value], ty: Type) {
        for i in str_leaves(&self.p.structs, ty) {
            self.on_block([values[i], values[i + 1]], self.rt.release);
        }
        for (i, id) in array_leaves(&self.p.structs, ty) {
            self.free_array(values[i], values[i + 1], id);
        }
    }

    /// Il valore che una variabile ceduta conserva: array nulli e stringhe vuote.
    pub(super) fn empty(&mut self, ty: Type) -> Vec<Value> {
        let structs = &self.p.structs;
        let leaves: Vec<Leaf> = match ty {
            Type::Struct(i) => structs[i].flat.clone(),
            Type::Array(id) => vec![Leaf::Ptr(id), Leaf::Len],
            Type::Str => vec![Leaf::Str, Leaf::StrTail],
            Type::Scalar(s) => vec![Leaf::Scalar(s)],
        };
        leaves
            .into_iter()
            .map(|l| match l {
                Leaf::Scalar(Scalar::F64) => self.b.ins().f64const(0.0),
                Leaf::Scalar(Scalar::Bool) => self.b.ins().iconst(types::I8, 0),
                Leaf::Str => self.int(small(b"").word),
                Leaf::StrTail => self.int(small(b"").tail),
                Leaf::Scalar(Scalar::I64) | Leaf::Ptr(_) | Leaf::Len => self.int(0),
            })
            .collect()
    }

    /// Cede la variabile: il suo valore passa a chi lo riceve.
    pub(super) fn cede(&mut self, var: usize) -> Vec<Value> {
        let values = self.use_var(var);
        let empty = self.empty(self.f.locals[var]);
        self.def_var(var, &empty);
        values
    }

    /// Il valore di `e` con un riferimento proprio, da conservare.
    pub(super) fn take(&mut self, e: &TExpr) -> Vec<Value> {
        let v = self.expr(e);
        if let (false, Some(ty)) = (is_owned(e), e.ty) {
            debug_assert!(
                array_leaves(&self.p.structs, ty).is_empty() && !matches!(ty, Type::Array(_)),
                "un contenitore si cede o si copia"
            );
            self.retain(&v, ty);
        }
        v
    }

    /// Il valore di `e` da usare senza conservarlo. Se è un temporaneo, vive fino
    /// alla fine dell'istruzione.
    pub(super) fn borrow(&mut self, e: &TExpr) -> Vec<Value> {
        let v = self.expr(e);
        if let Some(ty) = e.ty {
            if is_owned(e) && self.needs_free(ty) {
                self.temps.push((v.clone(), ty));
            }
        }
        v
    }

    /// Libera i temporanei nati dopo `mark`, nel blocco in cui sono nati.
    pub(super) fn release_temps(&mut self, mark: usize) {
        while self.temps.len() > mark {
            let Some((values, ty)) = self.temps.pop() else {
                break;
            };
            self.release(&values, ty);
        }
    }

    /// Libera la variabile.
    pub(super) fn free(&mut self, var: usize) {
        let values = self.use_var(var);
        // Un elenco che può stare nella pila: il runtime guarda dove sta.
        if let Some(&slot) = self.spaces.get(&var) {
            let space = self.b.ins().stack_addr(PTR, slot, 0);
            self.call(self.rt.fields_free, &[values[0], values[1], space]);
            return;
        }
        self.release(&values, self.f.locals[var]);
    }

    /// Libera le variabili possedute dichiarate dopo `mark`, tranne `keep`.
    pub(super) fn free_from(&mut self, mark: usize, keep: Option<usize>) {
        for i in (mark..self.owned.len()).rev() {
            let v = self.owned[i];
            if Some(v) != keep {
                self.free(v);
            }
        }
    }

    /// Il temporaneo della radice, se c'è, e gli indici: tutti, da sinistra,
    /// prima di percorrere il posto.
    pub(super) fn indices(&mut self, p: &Place) -> (Option<Vec<Value>>, Vec<Value>) {
        let root = match &p.root {
            Root::Temp(e) => Some(self.borrow(e)),
            Root::Var(_) => None,
        };
        let mut indices = Vec::new();
        for s in &p.steps {
            match &s.kind {
                StepKind::Index(i) => indices.push(self.index(i)),
                // Di un testo solo da una vista il limite si controlla in un punto.
                StepKind::Byte(i) if p.steps.len() == 1 && self.viewed(p) => {
                    indices.push(self.index(i));
                }
                StepKind::Byte(i) => indices.push(self.scalar(i)),
                StepKind::Field(_) => {}
            }
        }
        (root, indices)
    }

    fn viewed(&self, p: &Place) -> bool {
        p.var().is_some_and(|v| self.views.contains_key(&v))
    }

    /// Percorre il posto, controllando i limiti da sinistra.
    pub(super) fn locate(&mut self, p: &Place, root: Option<Vec<Value>>, indices: &[Value]) -> Loc {
        let (mut loc, mut ty) = match (&p.root, root) {
            (Root::Var(var), _) => (Loc::Vars { var: *var, at: 0 }, self.f.locals[*var]),
            (Root::Temp(e), Some(values)) => (Loc::Values(values), e.ty.expect("tipo")),
            (Root::Temp(_), None) => unreachable!("il temporaneo si calcola con gli indici"),
        };
        let mut next = indices.iter().copied();
        for (n, step) in p.steps.iter().enumerate() {
            loc = match &step.kind {
                StepKind::Field(offset) => match loc {
                    Loc::Vars { var, at } => Loc::Vars {
                        var,
                        at: at + offset,
                    },
                    Loc::Values(v) => {
                        let len = parts(&self.p.structs, step.ty).len();
                        Loc::Values(v[*offset..offset + len].to_vec())
                    }
                    Loc::Memory { addr, .. } => Loc::Memory {
                        addr: self.b.ins().iadd_imm_s(addr, *offset as i64 * 8),
                        element: false,
                    },
                },
                StepKind::Index(at) => {
                    let array = self.read(&loc, ty);
                    let i = next.next().expect("indice calcolato");
                    // Solo il primo passo può essere l'indice di un ciclo su `len(a)`.
                    let certain = n == 0
                        && matches!((&p.root, &at.kind), (Root::Var(a), TKind::Var(v))
                            if self.inside.contains(&(*a, *v)));
                    // Provato prima del ciclo.
                    let certain = certain || self.proven.contains(&(&**at as *const TExpr));
                    if !certain {
                        self.check_index(i, array[1], p.pos);
                    }
                    let addr = self.element_addr(array[0], i, step.ty);
                    if let Root::Var(v) = p.root {
                        self.tag_element(v, addr);
                    }
                    Loc::Memory {
                        addr,
                        element: true,
                    }
                }
                StepKind::Byte(at) => {
                    let s = self.read(&loc, ty);
                    let s = [s[0], s[1]];
                    let i = next.next().expect("indice calcolato");
                    // Provato prima del ciclo.
                    let certain = self.proven.contains(&(&**at as *const TExpr));
                    // Un byte è l'ultimo passo: è il primo solo se la radice è il testo.
                    let view = match (p.var(), n) {
                        (Some(v), 0) => self.views.get(&v).copied(),
                        _ => None,
                    };
                    let byte = if let Some(view) = view {
                        if !certain {
                            self.check_index(i, view.len, p.pos);
                        }
                        self.view_byte(view, i)
                    } else {
                        self.str_byte(s, i, p.pos)
                    };
                    Loc::Values(vec![byte])
                }
            };
            ty = step.ty;
        }
        loc
    }

    /// Un solo confronto senza segno esclude anche gli indici negativi.
    pub(super) fn check_index(&mut self, i: Value, len: Value, pos: u32) {
        if let Some(open) = self.pending.remove(&i) {
            return self.check_open(i, len, &open, pos);
        }
        // Lo stesso indice sulla stessa lunghezza, già controllato poco sopra.
        if self.shared.opt && self.checked(len, i) {
            return;
        }
        let out = self.b.ins().icmp(IntCC::UnsignedGreaterThanOrEqual, i, len);
        self.trap_if(out, T_INDEX, pos);
        if self.shared.opt {
            self.record_check(len, i);
        }
    }

    pub(super) fn element_addr(&mut self, data: Value, i: Value, elem: Type) -> Value {
        let size = elem_size(&self.p.structs, elem);
        let offset = if size == 1 {
            i
        } else {
            let offset = self.b.ins().imul_imm_s(i, size);
            // L'indice è nell'array: controllato o provato.
            self.shared.hints.nsw.insert(offset);
            offset
        };
        self.b.ins().iadd(data, offset)
    }

    pub(super) fn read(&mut self, loc: &Loc, ty: Type) -> Vec<Value> {
        match loc {
            Loc::Vars { var, at } => {
                let len = parts(&self.p.structs, ty).len();
                let values = self.use_var(*var);
                values[*at..at + len].to_vec()
            }
            Loc::Values(v) => v.clone(),
            Loc::Memory { addr, .. } => self.load_parts(ty, *addr),
        }
    }

    pub(super) fn write(&mut self, loc: &Loc, ty: Type, values: &[Value]) {
        match loc {
            Loc::Vars { var, at } => {
                for (i, &v) in values.iter().enumerate() {
                    self.b.def_var(self.vars[*var][at + i], v);
                }
            }
            Loc::Memory { addr, element } => {
                // Solo un `bool` che è un intero elemento occupa un byte.
                if *element && ty == Type::Scalar(Scalar::Bool) {
                    self.b
                        .ins()
                        .store(MemFlagsData::trusted(), values[0], *addr, 0);
                } else {
                    self.store_parts(values, *addr);
                }
            }
            Loc::Values(_) => unreachable!("non si scrive in un valore senza nome"),
        }
    }

    /// Scrive il solo valore `at` della lista di `parts` di un posto: il vecchio
    /// lo ha già rilasciato chi ha calcolato il nuovo.
    pub(super) fn write_part(&mut self, loc: &Loc, ty: Type, at: usize, v: Value) {
        match loc {
            Loc::Vars { var, at: first } => self.b.def_var(self.vars[*var][first + at], v),
            Loc::Memory { addr, .. } => {
                // Un `bool` sciolto occupa un byte e si scrive con il posto intero.
                if ty == Type::Scalar(Scalar::Bool) {
                    self.write(loc, ty, &[v]);
                } else {
                    let addr = self.b.ins().iadd_imm_s(*addr, at as i64 * 8);
                    self.store_parts(&[v], addr);
                }
            }
            Loc::Values(_) => unreachable!("non si scrive in un valore senza nome"),
        }
    }

    /// Il posto e i valori che contiene ora, per chi lo modifica.
    pub(super) fn mut_target(&mut self, e: &TExpr) -> (Loc, Vec<Value>) {
        let TKind::Mut(p) = &e.kind else {
            unreachable!("serve un posto `mut`")
        };
        let (root, indices) = self.indices(p);
        let loc = self.locate(p, root, &indices);
        let values = self.read(&loc, e.ty.expect("tipo"));
        (loc, values)
    }

    /// Copia in profondità di un contenitore in prestito.
    pub(super) fn deep_copy(&mut self, mut values: Vec<Value>, ty: Type, pos: u32) -> Vec<Value> {
        self.retain(&values, ty);
        for (i, id) in array_leaves(&self.p.structs, ty) {
            let table = self.table();
            let id = self.int(i64::from(id));
            let pos = self.int(i64::from(pos));
            let args = [values[i], values[i + 1], table, id, pos];
            values[i] = self.call(self.rt.copy, &args)[0];
        }
        values
    }

    /// Dopo `array(n, v)` con `n` piccolo e letterale.
    fn restate(&mut self, data: Value, len: Value, elem: Type, values: &[Value]) {
        let size = elem_size(&self.p.structs, elem);
        let plain = str_leaves(&self.p.structs, elem).is_empty()
            && array_leaves(&self.p.structs, elem).is_empty();
        let Some(n @ 1..=MAX_KNOWN) = self.const_of(len) else {
            return;
        };
        if !(self.shared.opt && self.shared.llvm && plain && size >= 8) {
            return;
        }
        // Il runtime li ha già scritti: ripeterlo fa conoscere i valori a LLVM.
        for i in 0..n {
            let at = self.b.ins().iadd_imm_s(data, i * size);
            self.store_parts(values, at);
        }
    }

    /// `array(n, v)`.
    pub(super) fn filled(&mut self, len: Value, v: &TExpr, ty: Type, pos: u32) -> Vec<Value> {
        let Type::Array(id) = ty else {
            unreachable!("`array` dà un array")
        };
        let values = self.borrow(v);
        // Il runtime copia l'elemento da uno slot nello stack.
        let value = self.spill(&values);
        let table = self.table();
        let id = self.int(i64::from(id));
        let pos = self.int(i64::from(pos));
        let data = self.call(self.rt.alloc, &[len, table, id, value, pos])[0];
        self.restate(data, len, self.elem_of(ty), &values);
        vec![data, len]
    }
}
