//! Ciò che le regole di memoria garantiscono e LLVM non può ricavare: due variabili
//! contenitore diverse, nessuna in prestito dall'altra, sono memorie disgiunte, anche
//! dopo che si sono scambiate. Ogni radice che in un ciclo non cambia ha il suo scope:
//! i suoi elementi si accedono con `!alias.scope` e con `!noalias` per le altre, e i
//! byte dei testi con `!noalias` per tutte. Lo scope si dichiara appena prima del
//! ciclo, quindi vale per una sua esecuzione: uno scambio fuori non lo rompe.
//!
//! Uno scope sbagliato è un errore silenzioso: nel dubbio niente scope.

use std::collections::{BTreeSet, HashSet};

use super::*;

/// I parametri in sola lettura possono essere lo stesso array (`f(a, a)`): hanno
/// tutti la stessa radice, e nessuno li cambia. Un `own` non è fra questi: è
/// l'unico padrone del suo contenitore, come un `mut`.
const READ_ONLY: usize = usize::MAX;

/// Di un accesso: lo scope della radice, se ne ha uno, e l'insieme degli scope
/// aperti in quel punto, in `Hints::sets`.
#[derive(Clone, Copy)]
pub(crate) struct Tag {
    pub(crate) own: Option<u32>,
    pub(crate) set: u32,
}

#[derive(Clone, Copy)]
enum From {
    /// Possiede il suo contenitore.
    Itself,
    /// È in prestito da questa variabile.
    Var(usize),
    /// Non si sa: niente scope.
    Unknown,
}

fn place_root(e: &TExpr) -> From {
    match &e.kind {
        TKind::Place(p) => p.var().map_or(From::Unknown, From::Var),
        TKind::Var(v) => From::Var(*v),
        TKind::Payload { var, .. } => From::Var(*var),
        _ => From::Unknown,
    }
}

fn walk(block: &[TStmt], from: &mut [From]) {
    for s in block {
        match s {
            TStmt::Borrow(v, e) => from[*v] = place_root(e),
            TStmt::ForEach(each) => {
                from[each.var] = From::Var(each.source);
                if let Some(init) = &each.init {
                    if !each.owns {
                        from[each.source] = place_root(init);
                    }
                }
            }
            TStmt::Match(m) if !m.owns => from[m.var] = place_root(&m.value),
            _ => {}
        }
        s.each_block(&mut |b| walk(b, from));
    }
}

/// Di ogni variabile, la radice: chi possiede la memoria che raggiunge.
pub(super) fn origins(f: &TFunc) -> Vec<Option<usize>> {
    let mut from = vec![From::Itself; f.locals.len()];
    walk(&f.body, &mut from);
    (0..f.locals.len())
        .map(|mut v| {
            // Una catena più lunga delle variabili sarebbe un giro: niente scope.
            for _ in 0..=f.locals.len() {
                match from[v] {
                    From::Itself => {
                        let shared = v < f.params && !f.muts[v] && !f.owns[v];
                        return Some(if shared { READ_ONLY } else { v });
                    }
                    From::Var(w) if w == v => return None,
                    From::Var(w) => v = w,
                    From::Unknown => return None,
                }
            }
            None
        })
        .collect()
}

/// Le variabili di cui il ciclo legge o scrive degli elementi.
fn indexed(s: &TStmt, out: &mut BTreeSet<usize>) {
    fn expr(e: &TExpr, out: &mut BTreeSet<usize>) {
        if let TKind::Place(p) = &e.kind {
            if let (Some(v), true) = (p.var(), p.has_index()) {
                out.insert(v);
            }
        }
        e.each_child(&mut |c| expr(c, out));
    }
    match s {
        TStmt::Store { place, .. } if place.has_index() => out.extend(place.var()),
        TStmt::ForEach(each) => {
            out.insert(each.source);
        }
        _ => {}
    }
    s.each_expr(&mut |e| expr(e, out));
    s.each_block(&mut |b| b.iter().for_each(|s| indexed(s, out)));
}

/// Le variabili in cui il blocco mette memoria che prima aveva un altro nome, e che
/// `group::changed` non conta: chi riceve un contenitore in un elemento
/// (`g[i] = riga`), e l'array nascosto di un `for ... in` su un valore nuovo.
fn gains(structs: &[TStruct], block: &[TStmt], out: &mut HashSet<usize>) {
    for s in block {
        match s {
            TStmt::Store { place, value, .. }
                if value.ty.is_some_and(|t| is_container(structs, t)) =>
            {
                out.extend(place.var());
            }
            TStmt::ForEach(each) if each.init.is_some() => {
                out.insert(each.source);
            }
            _ => {}
        }
        s.each_block(&mut |b| gains(structs, b, out));
    }
}

/// Ciò che c'era prima di aprire gli scope di un ciclo.
pub(super) struct Outer {
    active: usize,
    set: Option<u32>,
}

impl<'a> Gen<'a, '_> {
    /// Apre gli scope delle radici che il ciclo `body` usa e non cambia, e che un
    /// ciclo esterno non ha già aperto. Va chiamato prima di entrarci.
    pub(super) fn enter_scopes(&mut self, body: &'a [TStmt]) -> Outer {
        let outer = Outer {
            active: self.active.len(),
            set: self.set,
        };
        if !(self.shared.opt && self.shared.llvm) {
            return outer;
        }
        let mut used = BTreeSet::new();
        body.iter().for_each(|s| indexed(s, &mut used));
        let mut moving = HashSet::new();
        group::changed(body, &mut moving);
        gains(&self.p.structs, body, &mut moving);
        let roots: BTreeSet<usize> = used
            .iter()
            .filter_map(|&v| self.origin[v])
            .filter(|r| !moving.contains(r))
            .filter(|&r| !self.active.iter().any(|&(a, _)| a == r))
            .collect();
        if roots.is_empty() {
            return outer;
        }
        let mut new = Vec::with_capacity(roots.len());
        for root in roots {
            let scope = self.shared.scopes;
            self.shared.scopes += 1;
            self.active.push((root, scope));
            new.push(scope);
        }
        // Il traduttore dichiara qui gli scope.
        let marker = self.b.ins().nop();
        self.shared.hints.decls.insert(marker, new);
        self.set = Some(self.shared.hints.sets.len() as u32);
        let all = self.active.iter().map(|&(_, s)| s).collect();
        self.shared.hints.sets.push(all);
        outer
    }

    pub(super) fn leave_scopes(&mut self, outer: Outer) {
        self.active.truncate(outer.active);
        self.set = outer.set;
    }

    /// `address` è quello di un elemento (o di un suo campo) dell'array che sta nella
    /// variabile `var`.
    pub(super) fn tag_element(&mut self, var: usize, address: Value) {
        let (Some(set), Some(root)) = (self.set, self.origin.get(var).copied().flatten()) else {
            return;
        };
        if let Some(&(_, scope)) = self.active.iter().find(|&&(r, _)| r == root) {
            self.shared.hints.tags.insert(
                address,
                Tag {
                    own: Some(scope),
                    set,
                },
            );
        }
    }

    /// `address` è dentro il blocco di un testo, che non è mai un array.
    pub(super) fn tag_text(&mut self, address: Value) {
        if let Some(set) = self.set {
            self.shared
                .hints
                .tags
                .insert(address, Tag { own: None, set });
        }
    }
}
