//! I controlli di un ciclo interno raggruppati prima del ciclo.
//!
//! In un `for v in lo..end` senza cicli dentro, gli indici affini in `v` (somme,
//! differenze e prodotti di `v`, letterali, lunghezze e variabili che il corpo
//! non cambia, mai `v * v`) sono monotoni in `v`, e così ogni passaggio del loro
//! calcolo. Se calcolati in `lo` e in `end - 1` non vanno in overflow e cadono
//! nell'array, lo stesso vale per tutti i giri in mezzo. In quel caso si esegue
//! una copia del corpo senza quei controlli; altrimenti, o se non ci sono giri,
//! il ciclo di sempre, con i suoi trap al loro posto. Il controllo può essere
//! più severo dei giri davvero fatti (rami non presi, `break`): costa solo il
//! guadagno.

use std::collections::{HashMap, HashSet};

use super::*;

/// Oltre, il controllo preliminare e la copia del corpo non convengono.
const MAX_CHECKS: usize = 24;
/// Un corpo più grande non si copia.
pub(super) const MAX_NODES: usize = 150;
/// Cicli copiati per programma: oltre, la compilazione crescerebbe troppo.
pub(super) const MAX_COPIES: usize = 64;

pub(super) struct Plan<'a> {
    /// `(array o testo, indice)`: l'indice deve caderci dentro in ogni giro.
    accesses: Vec<(usize, &'a TExpr)>,
    /// Gli stessi, senza ripetizioni: quelli da controllare.
    distinct: Vec<(usize, &'a TExpr)>,
    /// Somme, differenze e prodotti affini fuori dagli indici: non devono andare
    /// in overflow.
    chains: Vec<&'a TExpr>,
}

/// `Some(true)` se `e` dipende da `v`, `Some(false)` se è invariante, `None` se
/// non è una funzione affine di `v`.
fn affine(e: &TExpr, v: usize, changed: &HashSet<usize>) -> Option<bool> {
    let i64_type = e.ty == Some(Type::Scalar(Scalar::I64));
    match &e.kind {
        TKind::Int(_) => Some(false),
        TKind::Var(x) if *x == v => Some(true),
        TKind::Var(x) => (i64_type && !changed.contains(x)).then_some(false),
        TKind::Builtin(Builtin::Len, args) => match args[0].kind {
            TKind::Var(a) if !changed.contains(&a) => Some(false),
            _ => None,
        },
        TKind::Chain(first, rest) if i64_type => {
            let mut depends = affine(first, v, changed)?;
            for (op, _, x) in rest {
                let other = affine(x, v, changed)?;
                match op {
                    BinOp::Add | BinOp::Sub => {}
                    BinOp::Mul if !(depends && other) => {}
                    _ => return None,
                }
                depends |= other;
            }
            Some(depends)
        }
        _ => None,
    }
}

pub(super) fn has_loop(block: &[TStmt]) -> bool {
    block.iter().any(|s| {
        let mut found = matches!(
            s,
            TStmt::While(..) | TStmt::For { .. } | TStmt::ParFor(_) | TStmt::ForEach(_)
        );
        s.each_block(&mut |b| found |= has_loop(b));
        found
    })
}

/// Le variabili di cui nel blocco può cambiare il valore o la lunghezza, e quelle
/// che vi nascono. La fonte è `accesses`: ogni modo di cambiare una variabile,
/// presente o futuro, compare lì. Scrivere dietro un indice non cambia la radice.
pub(super) fn changed(block: &[TStmt], out: &mut HashSet<usize>) {
    for s in block {
        let element = match s {
            TStmt::Store { place, .. } if place.has_index() => place.var(),
            _ => None,
        };
        s.accesses(&mut |v, access, _| {
            let same_length = access == Access::Write && Some(v) == element;
            if access != Access::Read && !same_length {
                out.insert(v);
            }
        });
        match s {
            TStmt::Let(v, _) | TStmt::Borrow(v, _) => {
                out.insert(*v);
            }
            _ => {}
        }
        s.each_block(&mut |b| changed(b, out));
    }
}

/// Come `changed`, ma un `mut` che la funzione chiamata non cambia non conta: di un
/// array riscrive al più gli elementi, e `len` resta quella.
pub(super) fn altered(funcs: &[TFunc], block: &[TStmt], out: &mut HashSet<usize>) {
    fn expr(funcs: &[TFunc], e: &TExpr, out: &mut HashSet<usize>) {
        if let Some((v, access, _)) = e.own_access() {
            if access != Access::Read {
                out.insert(v);
            }
        }
        let keeps = |i: usize| match &e.kind {
            TKind::Call(g, _) => funcs[*g].changed[i].is_empty(),
            TKind::Builtin(Builtin::Sort | Builtin::Swap, _) => i == 0,
            _ => false,
        };
        let mut i = 0;
        e.each_child(&mut |c| {
            let whole = matches!(&c.kind, TKind::Mut(p) if p.steps.is_empty() && p.var().is_some());
            if !(whole && keeps(i)) {
                expr(funcs, c, out);
            }
            i += 1;
        });
    }
    for s in block {
        let element = match s {
            TStmt::Store { place, .. } if place.has_index() => place.var(),
            _ => None,
        };
        s.own_accesses(&mut |v, access, _| {
            let same_length = access == Access::Write && Some(v) == element;
            if access != Access::Read && !same_length {
                out.insert(v);
            }
        });
        if let TStmt::Let(v, _) | TStmt::Borrow(v, _) = s {
            out.insert(*v);
        }
        s.each_expr(&mut |e| expr(funcs, e, out));
        s.each_block(&mut |b| altered(funcs, b, out));
    }
}

pub(super) fn visit<'a>(e: &'a TExpr, f: &mut dyn FnMut(&'a TExpr)) {
    f(e);
    e.each_child(&mut |c| visit(c, f));
}

/// Ogni espressione del blocco, sottoespressioni comprese.
pub(super) fn exprs<'a>(block: &'a [TStmt], f: &mut dyn FnMut(&'a TExpr)) {
    for s in block {
        s.each_expr(&mut |e| visit(e, f));
        s.each_block(&mut |b| exprs(b, f));
    }
}

/// Gli indici delle scritture: stanno nel posto, non in un'espressione `Place`.
fn stores<'a>(f: &TFunc, block: &'a [TStmt], access: &mut dyn FnMut(usize, &'a TExpr)) {
    for s in block {
        if let TStmt::Store { place, .. } = s {
            if let Some((array, i)) = place.simple_element() {
                if matches!(f.locals[array], Type::Array(_)) {
                    access(array, i);
                }
            }
        }
        s.each_block(&mut |b| stores(f, b, access));
    }
}

/// `certain`: l'array il cui elemento `[v]` sta già nei limiti senza prove.
fn plan<'a>(
    funcs: &[TFunc],
    f: &TFunc,
    v: usize,
    certain: Option<usize>,
    body: &'a [TStmt],
) -> Option<Plan<'a>> {
    if has_loop(body) {
        return None;
    }
    // `v` non può cambiare: il linguaggio vieta di assegnarla e di cederla.
    let mut moving = HashSet::new();
    altered(funcs, body, &mut moving);
    let mut accesses: Vec<(usize, &TExpr)> = Vec::new();
    let mut chains: Vec<&TExpr> = Vec::new();
    let mut nodes = 0;
    let mut access = |array: usize, index: &'a TExpr| {
        // Lo stesso indice sullo stesso array si controlla una volta sola, ma
        // ogni nodo va ricordato: la prova vale per ciascuno.
        if !moving.contains(&array) && affine(index, v, &moving).is_some() {
            accesses.push((array, index));
        }
    };
    exprs(body, &mut |e| {
        nodes += 1;
        match &e.kind {
            // Solo `a[i]`, anche di un testo: in `grid[i][j]` i controlli restano.
            TKind::Place(p) => {
                if let Some((array, i)) = p.simple_element().or_else(|| p.simple_byte()) {
                    access(array, i);
                }
            }
            TKind::Chain(..) if affine(e, v, &moving).is_some() => chains.push(e),
            _ => {}
        }
    });
    stores(f, body, &mut access);
    // Di ogni espressione basta la più esterna: calcolarla controlla anche le parti.
    let mut inside = HashSet::new();
    let roots = accesses.iter().map(|a| a.1).chain(chains.iter().copied());
    for root in roots {
        visit(root, &mut |e| {
            if !std::ptr::eq(e, root) {
                inside.insert(e as *const TExpr);
            }
        });
    }
    // Se ogni accesso è già certo la copia non toglierebbe nessun controllo.
    let known =
        |&(a, i): &(usize, &TExpr)| Some(a) == certain && matches!(i.kind, TKind::Var(x) if x == v);
    if accesses.iter().all(known) {
        return None;
    }
    chains.retain(|&e| {
        !inside.contains(&(e as *const TExpr)) && !accesses.iter().any(|a| std::ptr::eq(a.1, e))
    });
    let mut distinct: Vec<(usize, &TExpr)> = Vec::new();
    for &(a, i) in &accesses {
        if !distinct.iter().any(|&(b, j)| a == b && select::same(i, j)) {
            distinct.push((a, i));
        }
    }
    (distinct.len() + chains.len() <= MAX_CHECKS && nodes <= MAX_NODES).then_some(Plan {
        accesses,
        distinct,
        chains,
    })
}

/// Gli indici e i conti che il controllo raggruppato di questo ciclo proverebbe.
type Proofs<'a> = (Vec<&'a TExpr>, Vec<&'a TExpr>);

pub(super) fn proofs<'a>(
    funcs: &[TFunc],
    f: &TFunc,
    v: usize,
    body: &'a [TStmt],
) -> Option<Proofs<'a>> {
    let plan = plan(funcs, f, v, None, body)?;
    Some((plan.distinct.iter().map(|d| d.1).collect(), plan.chains))
}

impl<'a> Gen<'a, '_> {
    pub(super) fn group_plan(
        &self,
        v: usize,
        certain: Option<(usize, usize)>,
        body: &'a [TStmt],
    ) -> Option<Plan<'a>> {
        if !self.shared.opt || self.shared.copies >= MAX_COPIES {
            return None;
        }
        plan(&self.p.funcs, self.f, v, certain.map(|c| c.0), body)
    }

    /// Controlli senza trap prima del ciclo veloce: al primo dubbio si salta a
    /// `slow`, subito, così nessun flag resta in giro.
    pub(super) fn group_check(
        &mut self,
        plan: &Plan<'a>,
        v: usize,
        lo: Value,
        end: Value,
        slow: Block,
    ) {
        let constant = (self.const_of(lo), self.const_of(end));
        if !matches!(constant, (Some(a), Some(b)) if a < b) {
            let empty = self.b.ins().icmp(IntCC::SignedGreaterThanOrEqual, lo, end);
            self.give_up(empty, slow);
        }
        // Con `lo < end`, `end - 1` non va in overflow.
        let last = match constant {
            (_, Some(k)) => self.int(k.wrapping_sub(1)),
            _ => {
                let last = self.b.ins().iadd_imm_s(end, -1);
                self.shared.hints.nsw.insert(last);
                last
            }
        };
        // Le parti che non dipendono da `v` si calcolano una volta sola.
        let mut fixed = HashMap::new();
        // L'ordine è quello di `interval::Proof`: ogni prova conta sulle precedenti.
        for (at, is_last) in [(last, true), (lo, false)] {
            for &(array, index) in &plan.distinct {
                let known = self.proof(index);
                if !is_last && known.rising {
                    continue;
                }
                let plain = if is_last { known.last } else { known.first };
                let i = if plain {
                    self.wrapped(index, v, at)
                } else {
                    self.at(index, v, at, slow, &mut fixed).0
                };
                let len = self.length(array);
                let out = self.b.ins().icmp(IntCC::UnsignedGreaterThanOrEqual, i, len);
                self.give_up(out, slow);
            }
        }
        for &e in &plan.chains {
            if !self.proof(e).exact {
                self.at(e, v, last, slow, &mut fixed);
                self.at(e, v, lo, slow, &mut fixed);
            }
        }
    }

    fn proof(&self, e: &TExpr) -> interval::Proof {
        let at = e as *const TExpr;
        self.shared
            .known
            .proofs
            .get(&at)
            .copied()
            .unwrap_or_default()
    }

    /// Come `at`, senza guardare gli overflow: se ce n'è uno, o non può esserci o il
    /// risultato non passa il limite.
    fn wrapped(&mut self, e: &TExpr, v: usize, value: Value) -> Value {
        match &e.kind {
            TKind::Int(k) => self.int(*k),
            TKind::Var(x) if *x == v => value,
            TKind::Var(x) => self.use_var(*x)[0],
            TKind::Builtin(Builtin::Len, args) => {
                let TKind::Var(a) = args[0].kind else {
                    unreachable!("`affine` lo esclude")
                };
                self.length(a)
            }
            TKind::Chain(first, rest) => {
                let mut acc = self.wrapped(first, v, value);
                for (op, _, x) in rest {
                    let x = self.wrapped(x, v, value);
                    acc = match op {
                        BinOp::Add => self.b.ins().iadd(acc, x),
                        BinOp::Sub => self.b.ins().isub(acc, x),
                        _ => self.b.ins().imul(acc, x),
                    };
                }
                acc
            }
            _ => unreachable!("`affine` lo esclude"),
        }
    }

    /// Quanti elementi ha un array, o byte un testo.
    pub(super) fn length(&mut self, var: usize) -> Value {
        if let Some(view) = self.views.get(&var) {
            return view.len;
        }
        let v = self.use_var(var);
        if self.f.locals[var] == Type::Str {
            self.str_len([v[0], v[1]])
        } else {
            v[1]
        }
    }

    pub(super) fn give_up(&mut self, when: Value, slow: Block) {
        let go_on = self.b.create_block();
        self.branch(when, slow, go_on);
        self.b.switch_to_block(go_on);
    }

    /// Il valore di un'espressione affine con `v` uguale a `value`, senza trap, e
    /// se dipende da `v`: all'overflow si salta a `slow`.
    fn at(
        &mut self,
        e: &TExpr,
        v: usize,
        value: Value,
        slow: Block,
        fixed: &mut HashMap<*const TExpr, Value>,
    ) -> (Value, bool) {
        if let Some(&known) = fixed.get(&(e as *const TExpr)) {
            return (known, false);
        }
        let (result, depends) = match &e.kind {
            TKind::Int(k) => (self.int(*k), false),
            TKind::Var(x) if *x == v => (value, true),
            TKind::Var(x) => (self.use_var(*x)[0], false),
            TKind::Builtin(Builtin::Len, args) => {
                let TKind::Var(a) = args[0].kind else {
                    unreachable!("`affine` lo esclude")
                };
                let len = self.length(a);
                (len, false)
            }
            TKind::Chain(first, rest) => {
                let (mut acc, mut depends) = self.at(first, v, value, slow, fixed);
                for (op, _, x) in rest {
                    let (x, other) = self.at(x, v, value, slow, fixed);
                    acc = self.quiet_op(*op, acc, x, slow);
                    depends |= other;
                }
                (acc, depends)
            }
            _ => unreachable!("`affine` lo esclude"),
        };
        if !depends {
            fixed.insert(e, result);
        }
        (result, depends)
    }

    /// `a op b` senza trap: all'overflow si salta a `slow`. Fra due costanti il
    /// conto si fa qui, e le somme con zero non chiedono controlli.
    fn quiet_op(&mut self, op: BinOp, a: Value, b: Value, slow: Block) -> Value {
        match (op, self.const_of(a), self.const_of(b)) {
            (_, Some(x), Some(y)) => {
                let folded = match op {
                    BinOp::Add => x.checked_add(y),
                    BinOp::Sub => x.checked_sub(y),
                    _ => x.checked_mul(y),
                };
                if let Some(k) = folded {
                    return self.int(k);
                }
            }
            (BinOp::Add | BinOp::Sub, _, Some(0)) | (BinOp::Mul, _, Some(1)) => return a,
            (BinOp::Add, Some(0), _) | (BinOp::Mul, Some(1), _) => return b,
            _ => {}
        }
        let (r, overflow) = match op {
            BinOp::Add => self.b.ins().sadd_overflow(a, b),
            BinOp::Sub => self.b.ins().ssub_overflow(a, b),
            _ => self.b.ins().smul_overflow(a, b),
        };
        self.give_up(overflow, slow);
        r
    }

    /// Da qui fino a `unprove` i controlli del piano non si emettono.
    pub(super) fn prove(&mut self, plan: &Plan<'a>) {
        for &(_, index) in &plan.accesses {
            self.proven.insert(index);
        }
        let roots = plan.accesses.iter().map(|a| a.1);
        for root in roots.chain(plan.chains.iter().copied()) {
            visit(root, &mut |e| {
                if matches!(e.kind, TKind::Chain(..)) {
                    self.exact.insert(e);
                }
            });
        }
    }

    pub(super) fn unprove(&mut self) {
        self.proven.clear();
        self.exact.clear();
    }
}
