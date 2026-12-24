//! Che cosa una funzione può cambiare dei suoi parametri `mut`.
//!
//! Un parametro entra con i suoi valori piatti. Tornano al chiamante solo quelli
//! che la funzione può cambiare: scalari e stringhe scritti, array che crescono,
//! calano o sono riassegnati. Le scritture dietro un indice stanno in memoria e
//! il chiamante le vede già. Sbagliare per difetto vorrebbe dire liberare due
//! volte: ogni nuovo modo di scrivere in una variabile deve comparire qui.

use crate::diag::Span;
use crate::tast::*;

/// Quanti valori piatti occupa un tipo.
fn width(structs: &[TStruct], t: Type) -> usize {
    match t {
        Type::Scalar(_) => 1,
        Type::Str | Type::Array(_) => 2,
        Type::Struct(i) => structs[i].flat.len(),
    }
}

/// Il primo posto piatto di un posto fatto di soli campi; `None` se passa per un
/// indice, e allora ciò che si scrive sta in memoria.
fn direct(p: &Place) -> Option<usize> {
    p.steps.iter().try_fold(0, |at, s| match s.kind {
        StepKind::Field(offset) => Some(at + offset),
        StepKind::Index(_) | StepKind::Byte(_) => None,
    })
}

/// Di ogni funzione e di ogni suo parametro `mut`: i posti che può cambiare e
/// l'istruzione che per prima lo fa.
pub(super) type Effects = Vec<Vec<(Places, Option<Span>)>>;

/// `mut` da un parametro a un altro: ciò che cambia in quello chiamato cambia,
/// spostato di `at`, in quello che lo passa.
struct Edge {
    func: usize,
    param: usize,
    at: usize,
}

struct Walk<'a> {
    structs: &'a [TStruct],
    f: &'a TFunc,
    func: usize,
    all: Effects,
    /// Di ogni parametro, chi glielo passa.
    edges: Vec<Vec<Vec<Edge>>>,
}

impl Walk<'_> {
    fn is_mut(&self, var: usize) -> bool {
        var < self.f.params && self.f.muts[var]
    }

    fn mark(&mut self, var: usize, changed: Places, why: Span) {
        if self.is_mut(var) {
            let slot = &mut self.all[self.func][var];
            slot.0 = slot.0.with(changed, 0);
            slot.1.get_or_insert(why);
        }
    }

    fn expr(&mut self, e: &TExpr) {
        match &e.kind {
            TKind::Builtin(Builtin::Push | Builtin::Pop, args) => {
                if let Some(TKind::Mut(p)) = args.first().map(|a| &a.kind) {
                    if let (Some(var), Some(at)) = (p.var(), direct(p)) {
                        // La coppia puntatore e lunghezza.
                        self.mark(var, Places::span(at, 2), e.span());
                    }
                }
            }
            TKind::Call(g, args) => {
                for (i, a) in args.iter().enumerate() {
                    let TKind::Mut(p) = &a.kind else {
                        continue;
                    };
                    if let (Some(var), Some(at)) = (p.var(), direct(p)) {
                        if self.is_mut(var) {
                            self.edges[*g][i].push(Edge {
                                func: self.func,
                                param: var,
                                at,
                            });
                        }
                    }
                }
            }
            _ => {}
        }
        e.each_child(&mut |c| self.expr(c));
    }

    fn block(&mut self, block: &[TStmt]) {
        for s in block {
            match s {
                TStmt::Assign { var, span, .. } if *var < self.f.params => {
                    let all = Places::span(0, width(self.structs, self.f.locals[*var]));
                    self.mark(*var, all, *span);
                }
                TStmt::Store { place, .. } => {
                    if let (Some(var), Some(at), Some(last)) =
                        (place.var(), direct(place), place.steps.last())
                    {
                        let all = Places::span(at, width(self.structs, last.ty));
                        self.mark(var, all, place.span());
                    }
                }
                _ => {}
            }
            s.each_expr(&mut |e| self.expr(e));
            s.each_block(&mut |b| self.block(b));
        }
    }
}

/// Il punto fisso sulle chiamate, ricorsione compresa: si parte da ciò che ogni
/// funzione scrive da sé, poi ogni bit nuovo risale a chi ha passato quel
/// parametro. Un bit si accende una volta sola: il costo è lineare.
pub(super) fn effects(structs: &[TStruct], funcs: &[TFunc]) -> Effects {
    let Some(first) = funcs.first() else {
        return Vec::new();
    };
    let mut walk = Walk {
        structs,
        f: first,
        func: 0,
        all: funcs
            .iter()
            .map(|f| vec![(Places::default(), None); f.params])
            .collect(),
        edges: funcs
            .iter()
            .map(|f| (0..f.params).map(|_| Vec::new()).collect())
            .collect(),
    };
    for (i, f) in funcs.iter().enumerate() {
        (walk.f, walk.func) = (f, i);
        walk.block(&f.body);
    }
    let Walk { mut all, edges, .. } = walk;
    let mut pending: Vec<(usize, usize)> = Vec::new();
    for (i, params) in all.iter().enumerate() {
        pending.extend(
            (0..params.len())
                .filter(|&p| !params[p].0.is_empty())
                .map(|p| (i, p)),
        );
    }
    while let Some((g, i)) = pending.pop() {
        let (changed, why) = all[g][i];
        for e in &edges[g][i] {
            let slot = &mut all[e.func][e.param];
            let new = slot.0.with(changed, e.at);
            if new != slot.0 {
                slot.0 = new;
                slot.1 = slot.1.or(why);
                pending.push((e.func, e.param));
            }
        }
    }
    all
}
