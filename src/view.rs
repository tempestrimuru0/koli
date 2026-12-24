//! Le `str` che un ciclo legge byte per byte e non cambia: puntatore ai byte e
//! lunghezza si calcolano una volta prima del ciclo, così nel corpo la forma corta e
//! quella lunga si leggono allo stesso modo, senza diramazioni.

use super::*;

/// Puntatore ai byte e lunghezza. Gli 8 byte prima di `ptr` si possono leggere.
#[derive(Clone, Copy)]
pub(super) struct View {
    pub(super) ptr: Value,
    pub(super) len: Value,
}

/// Le variabili che nascono nei cicli annidati, che `group::changed` non dà: prima
/// del ciclo esterno non hanno un valore.
fn born(block: &[TStmt], out: &mut HashSet<usize>) {
    for s in block {
        match s {
            TStmt::ForEach(e) => {
                out.extend([e.var, e.source]);
                out.extend(e.index);
            }
            TStmt::ParFor(p) => out.extend([p.var, p.row]),
            _ => {}
        }
        s.each_block(&mut |b| born(b, out));
    }
}

/// Le variabili `str` di cui il ciclo legge un byte, ciascuna una volta.
fn read(s: &TStmt, out: &mut Vec<usize>) {
    s.each_expr(&mut |e| {
        group::visit(e, &mut |e| {
            if let TKind::Place(p) = &e.kind {
                if let Some((v, _)) = p.simple_byte().filter(|(v, _)| !out.contains(v)) {
                    out.push(v);
                }
            }
        });
    });
    s.each_block(&mut |b| b.iter().for_each(|s| read(s, out)));
}

impl<'a> Gen<'a, '_> {
    /// Apre le viste di un ciclo, che `body` contiene per intero, condizione compresa.
    /// Ritorna quelle aperte qui, da chiudere dopo il ciclo.
    pub(super) fn open_views(&mut self, body: &'a [TStmt]) -> Vec<usize> {
        let mut vars = Vec::new();
        if !self.shared.opt {
            return vars;
        }
        body.iter().for_each(|s| read(s, &mut vars));
        if vars.is_empty() {
            return vars;
        }
        let mut moving = HashSet::new();
        group::changed(body, &mut moving);
        born(body, &mut moving);
        vars.retain(|v| !moving.contains(v) && !self.views.contains_key(v));
        for &v in &vars {
            let s = self.use_var(v);
            let view = self.view([s[0], s[1]]);
            self.views.insert(v, view);
        }
        vars
    }

    pub(super) fn close_views(&mut self, opened: Vec<usize>) {
        for v in opened {
            self.views.remove(&v);
        }
    }

    /// Una corta si copia in uno slot, dopo una parola di zeri.
    pub(super) fn view(&mut self, s: Text) -> View {
        let zero = self.int(0);
        let slot = self.spill(&[zero, s[0], s[1]]);
        let short = self.b.ins().iadd_imm_s(slot, 8);
        let long = self.b.ins().iadd_imm_s(s[0], DATA as i64);
        let is_long = self.is_long(s);
        let ptr = self.b.ins().select(is_long, long, short);
        self.shared.hints.ptr.extend([long, ptr]);
        let len = self.str_len(s);
        View { ptr, len }
    }

    /// `s[i]` da una vista, con `i` già controllato.
    pub(super) fn view_byte(&mut self, view: View, i: Value) -> Value {
        let at = self.b.ins().iadd(view.ptr, i);
        self.tag_text(at);
        let flags = MemFlagsData::trusted();
        let byte = self.b.ins().load(types::I8, flags, at, 0);
        self.b.ins().uextend(types::I64, byte)
    }
}
