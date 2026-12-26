//! `let f = fields(s)` che non scappa: fino a 8 pezzi l'elenco sta nella pila.
//!
//! Vale solo se in tutta la funzione `f` compare come `len(f)` o in una lettura di
//! `f[i]`. Ogni altro uso tiene l'elenco normale: nel dubbio no.

use std::collections::HashSet;

use super::*;

/// I campi che un elenco nella pila può tenere.
pub(super) const ROOM: usize = 8;

/// Le variabili di `f` il cui elenco può stare nella pila.
pub(super) fn fields_on_stack(f: &TFunc) -> HashSet<usize> {
    let mut declared = HashSet::new();
    let mut escaped = HashSet::new();
    block(&f.body, false, &mut declared, &mut escaped);
    declared.retain(|v| !escaped.contains(v));
    declared
}

fn block(stmts: &[TStmt], par: bool, declared: &mut HashSet<usize>, escaped: &mut HashSet<usize>) {
    for s in stmts {
        match s {
            TStmt::Let(var, value)
                if !par && matches!(value.kind, TKind::Builtin(Builtin::Fields, _)) =>
            {
                declared.insert(*var);
            }
            // Un prestito, di qualunque genere.
            TStmt::Borrow(_, place) => place.accesses(&mut |v, _, _| {
                escaped.insert(v);
            }),
            TStmt::ParFor(p) => escaped.extend(&p.captures),
            _ => {}
        }
        // Destinazioni, radici percorse da un `for` o divise.
        s.own_accesses(&mut |v, _, _| {
            escaped.insert(v);
        });
        s.each_expr(&mut |e| expr(e, escaped));
        let par = par || matches!(s, TStmt::ParFor(_));
        s.each_block(&mut |b| block(b, par, declared, escaped));
    }
}

fn expr(e: &TExpr, escaped: &mut HashSet<usize>) {
    match &e.kind {
        TKind::Builtin(Builtin::Len, args) if matches!(args[0].kind, TKind::Var(_)) => return,
        // La lettura di `f[i]`, anche con altri passi dopo.
        TKind::Place(p) if matches!(p.steps.first().map(|s| &s.kind), Some(StepKind::Index(_))) => {
            return p.each_child(&mut |c| expr(c, escaped));
        }
        _ => {}
    }
    if let Some((v, _, _)) = e.own_access() {
        escaped.insert(v);
    }
    e.each_child(&mut |c| expr(c, escaped));
}
