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
    /// `(array, indice)` con per indice una variabile che prende solo il valore di
    /// quella del ciclo: basta che sia nei limiti all'inizio.
    picked: Vec<(usize, &'a TExpr)>,
    counted: Vec<Counted<'a>>,
    /// Indici che leggono una variabile nata nel giro da un indice di `accesses`.
    aliased: Vec<&'a TExpr>,
    /// Le somme che fanno crescere i contatori.
    steps: Vec<&'a TExpr>,
}

/// Un accesso il cui indice è un contatore.
struct Counted<'a> {
    array: usize,
    index: &'a TExpr,
    /// Di quanto cresce al più a ogni giro.
    step: i64,
    early: bool,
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

/// Ciò che un'espressione cambia, come in `altered`.
fn altered_by(funcs: &[TFunc], e: &TExpr, out: &mut HashSet<usize>) {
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
            altered_by(funcs, c, out);
        }
        i += 1;
    });
}

/// Come `changed`, ma un `mut` che la funzione chiamata non cambia non conta: di un
/// array riscrive al più gli elementi, e `len` resta quella.
pub(super) fn altered(funcs: &[TFunc], block: &[TStmt], out: &mut HashSet<usize>) {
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
        s.each_expr(&mut |e| altered_by(funcs, e, out));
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

/// Un passo dell'esecuzione di un giro, nell'ordine in cui avviene.
enum Event<'a> {
    Expr(&'a TExpr),
    /// `(array o testo, indice)`.
    Access(usize, &'a TExpr),
    Set(usize, &'a TExpr),
    /// Nasce qui, con questo valore.
    Define(usize, &'a TExpr),
    /// La variabile cambia in un altro modo.
    Spoil(usize),
}

/// Gli eventi di un'espressione e delle sue parti.
fn expr_events<'a>(funcs: &[TFunc], e: &'a TExpr, f: &mut dyn FnMut(Event<'a>)) {
    visit(e, &mut |e| {
        f(Event::Expr(e));
        // Solo `a[i]`, anche di un testo: in `grid[i][j]` i controlli restano.
        if let TKind::Place(p) = &e.kind {
            if let Some((array, i)) = p.simple_element().or_else(|| p.simple_byte()) {
                f(Event::Access(array, i));
            }
        }
    });
    let mut spoiled = HashSet::new();
    altered_by(funcs, e, &mut spoiled);
    spoiled.into_iter().for_each(|v| f(Event::Spoil(v)));
}

/// Gli eventi di un blocco senza cicli: ciò che viene prima qui viene prima, o in
/// un altro ramo, anche quando si esegue.
fn events<'a>(funcs: &[TFunc], f: &TFunc, block: &'a [TStmt], out: &mut dyn FnMut(Event<'a>)) {
    for s in block {
        s.each_expr(&mut |e| expr_events(funcs, e, out));
        match s {
            TStmt::Assign { var, value, .. } => out(Event::Set(*var, value)),
            TStmt::Let(v, e) => out(Event::Define(*v, e)),
            TStmt::Borrow(v, _) => out(Event::Spoil(*v)),
            TStmt::Store { place, hoisted, .. } => {
                hoisted.iter().for_each(|h| out(Event::Define(h.0, &h.1)));
                match place.simple_element() {
                    Some((array, i)) if matches!(f.locals[array], Type::Array(_)) => {
                        out(Event::Access(array, i));
                    }
                    _ if place.has_index() => {}
                    _ => place.var().into_iter().for_each(|v| out(Event::Spoil(v))),
                }
            }
            _ => s.own_accesses(&mut |v, access, _| {
                if access != Access::Read {
                    out(Event::Spoil(v));
                }
            }),
        }
        s.each_block(&mut |b| events(funcs, f, b, out));
    }
}

/// Come cambia in un giro una variabile usata da indice.
#[derive(Clone, Copy)]
enum Role<'a> {
    /// Prende solo il valore della variabile del ciclo: l'espressione che la legge.
    Pick(&'a TExpr),
    /// Nasce nel giro con questo valore affine, e non cambia.
    Alias(&'a TExpr),
    /// Cresce al più di tanto a giro; `from` è il primo evento in cui lo fa.
    Count {
        step: i64,
        from: usize,
    },
    Other,
}

/// `x + k` con `k` letterale positivo e piccolo.
fn grows(var: usize, value: &TExpr) -> Option<i64> {
    let TKind::Chain(first, rest) = &value.kind else {
        return None;
    };
    match (&first.kind, rest.as_slice()) {
        (TKind::Var(x), [(BinOp::Add, _, k)]) if *x == var => match k.kind {
            TKind::Int(k @ 1..=1024) => Some(k),
            _ => None,
        },
        _ => None,
    }
}

/// La condizione di un `while`, che si ricalcola in fondo a ogni giro: ciò che cambia
/// si muove come se stesse nel corpo.
struct After<'a> {
    cond: &'a TExpr,
    /// Ogni giro che prosegue sposta il contatore di almeno uno: i giri non sono più
    /// dei valori fra il primo e l'ultimo.
    advances: bool,
}

/// `certain`: l'array il cui elemento `[v]` sta già nei limiti senza prove.
fn plan<'a>(
    funcs: &[TFunc],
    f: &TFunc,
    v: usize,
    certain: Option<usize>,
    body: &'a [TStmt],
    after: Option<After<'a>>,
) -> Option<Plan<'a>> {
    if has_loop(body) {
        return None;
    }
    let mut moving = HashSet::new();
    altered(funcs, body, &mut moving);
    if let Some(after) = &after {
        altered_by(funcs, after.cond, &mut moving);
    }
    let mut accesses: Vec<(usize, &TExpr)> = Vec::new();
    let mut chains: Vec<&TExpr> = Vec::new();
    // Gli indici che non sono affini: una variabile, e quando si legge.
    let mut loose: Vec<(usize, &TExpr, usize, usize)> = Vec::new();
    let mut roles: HashMap<usize, Role> = HashMap::new();
    let mut steps: Vec<(usize, &TExpr)> = Vec::new();
    let (mut nodes, mut now) = (0, 0);
    let mut each = |event: Event<'a>| {
        now += 1;
        match event {
            Event::Expr(e) => {
                nodes += 1;
                if matches!(e.kind, TKind::Chain(..)) && affine(e, v, &moving).is_some() {
                    chains.push(e);
                }
            }
            // Lo stesso indice sullo stesso array si controlla una volta sola, ma
            // ogni nodo va ricordato: la prova vale per ciascuno.
            Event::Access(array, index) if !moving.contains(&array) => {
                if affine(index, v, &moving).is_some() {
                    accesses.push((array, index));
                } else if let TKind::Var(x) = index.kind {
                    loose.push((array, index, x, now));
                }
            }
            Event::Access(..) => {}
            Event::Set(x, _) if x == v => {}
            Event::Set(x, value) => {
                let old = roles.get(&x).copied();
                let grown = grows(x, value);
                if grown.is_some() {
                    steps.push((x, value));
                }
                let new = match (&value.kind, old, grown) {
                    (TKind::Var(y), None | Some(Role::Pick(_)), _) if *y == v => Role::Pick(value),
                    (_, None, Some(step)) => Role::Count { step, from: now },
                    (_, Some(Role::Count { step, from }), Some(more)) => Role::Count {
                        step: step + more,
                        from,
                    },
                    _ => Role::Other,
                };
                roles.insert(x, new);
            }
            Event::Define(x, value) => {
                let alias = !roles.contains_key(&x) && affine(value, v, &moving).is_some();
                let role = if alias {
                    Role::Alias(value)
                } else {
                    Role::Other
                };
                roles.insert(x, role);
            }
            Event::Spoil(x) => {
                roles.insert(x, Role::Other);
            }
        }
    };
    events(funcs, f, body, &mut each);
    if let Some(after) = &after {
        expr_events(funcs, after.cond, &mut each);
    }
    // In un `for` ogni giro avanza, anche con `continue`.
    let turns = after.is_none_or(|a| a.advances);
    let mut picked = Vec::new();
    let mut counted = Vec::new();
    let mut aliased = Vec::new();
    for (array, index, x, at) in loose {
        match roles.get(&x) {
            Some(Role::Pick(value)) => {
                accesses.push((array, value));
                picked.push((array, index));
            }
            Some(Role::Alias(value)) => {
                accesses.push((array, value));
                aliased.push(index);
            }
            Some(&Role::Count { step, from }) if turns => counted.push(Counted {
                array,
                index,
                step,
                // Letta prima di crescere, nell'ultimo giro le manca un passo.
                early: at < from,
            }),
            _ => {}
        }
    }
    // Un contatore che resta in un array non trabocca crescendo.
    let counts = |x: usize| {
        let of = |c: &Counted| matches!(c.index.kind, TKind::Var(y) if y == x);
        counted.iter().any(of)
    };
    let steps = steps.into_iter().filter(|s| counts(s.0));
    let steps = steps.map(|s| s.1).collect();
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
    if accesses.iter().all(known) && picked.is_empty() && counted.is_empty() {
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
    let checks = distinct.len() + chains.len() + picked.len() + counted.len();
    (checks <= MAX_CHECKS && nodes <= MAX_NODES).then_some(Plan {
        accesses,
        distinct,
        chains,
        picked,
        counted,
        aliased,
        steps,
    })
}

/// Vero se il blocco, che non ha cicli dentro, può passare al giro dopo prima della
/// fine.
fn continues(block: &[TStmt]) -> bool {
    block.iter().any(|s| {
        let mut found = matches!(s, TStmt::Continue);
        s.each_block(&mut |b| found |= continues(b));
        found
    })
}

/// Un `while` che conta: `while v < end { ...; v = v + passo }`, o all'indietro. Altre
/// condizioni possono seguire con `and`.
pub(super) struct Counting<'a> {
    pub(super) var: usize,
    bound: &'a TExpr,
    /// La condizione ammette anche `v == bound`.
    equal: bool,
    up: bool,
    step: &'a TExpr,
}

fn counting<'a>(funcs: &[TFunc], cond: &'a TExpr, body: &'a [TStmt]) -> Option<Counting<'a>> {
    let first = match &cond.kind {
        TKind::Chain(first, rest)
            if first.ty == Some(Type::Scalar(Scalar::Bool))
                && rest.iter().all(|r| r.0 == BinOp::And) =>
        {
            &**first
        }
        _ => cond,
    };
    let TKind::Chain(left, right) = &first.kind else {
        return None;
    };
    let (TKind::Var(v), [(op, _, bound)]) = (&left.kind, right.as_slice()) else {
        return None;
    };
    let (up, equal) = match op {
        BinOp::Lt => (true, false),
        BinOp::Le => (true, true),
        BinOp::Gt => (false, false),
        BinOp::Ge => (false, true),
        _ => return None,
    };
    let (
        Some(TStmt::Assign {
            var, value: next, ..
        }),
        true,
    ) = (body.last(), left.ty == Some(Type::Scalar(Scalar::I64)))
    else {
        return None;
    };
    let TKind::Chain(from, by) = &next.kind else {
        return None;
    };
    let (TKind::Var(x), [(sign, _, step)]) = (&from.kind, by.as_slice()) else {
        return None;
    };
    let toward = if up { BinOp::Add } else { BinOp::Sub };
    if var != v || x != v || *sign != toward {
        return None;
    }
    // `v` cambia solo in fondo; limite e passo non cambiano mai.
    let mut moving = HashSet::new();
    altered(funcs, &body[..body.len() - 1], &mut moving);
    altered_by(funcs, cond, &mut moving);
    if moving.contains(v) {
        return None;
    }
    moving.insert(*v);
    let fixed = |e: &TExpr| affine(e, *v, &moving) == Some(false);
    let forward = !matches!(step.kind, TKind::Int(k) if k < 0);
    (fixed(bound) && fixed(step) && forward).then_some(Counting {
        var: *v,
        bound,
        equal,
        up,
        step,
    })
}

/// Gli indici, con il loro array, e i conti che il controllo raggruppato di questo
/// ciclo proverebbe.
type Proofs<'a> = (Vec<(usize, &'a TExpr)>, Vec<&'a TExpr>);

pub(super) fn proofs<'a>(
    funcs: &[TFunc],
    f: &TFunc,
    v: usize,
    body: &'a [TStmt],
) -> Option<Proofs<'a>> {
    let plan = plan(funcs, f, v, None, body, None)?;
    Some((plan.distinct, plan.chains))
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
        plan(&self.p.funcs, self.f, v, certain.map(|c| c.0), body, None)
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
        self.check_plan(plan, v, [lo, last], slow);
    }

    /// Un `while` che conta, con il suo piano.
    pub(super) fn while_plan(
        &self,
        cond: &'a TExpr,
        body: &'a [TStmt],
    ) -> Option<(Counting<'a>, Plan<'a>)> {
        if !self.shared.opt || self.shared.copies >= MAX_COPIES {
            return None;
        }
        let funcs = &self.p.funcs;
        let counting = counting(funcs, cond, body)?;
        // Con un passo che può essere zero i giri non si contano, e nemmeno se
        // `continue` può saltare il passo, che sta in fondo al corpo. Chi esce con
        // `break`, `return` o `try` di giri ne fa di meno.
        let advances = matches!(counting.step.kind, TKind::Int(1..)) && !continues(body);
        let after = After { cond, advances };
        let plan = plan(funcs, self.f, counting.var, None, body, Some(after))?;
        Some((counting, plan))
    }

    /// Come `group_check`, dentro la condizione già vera di un `while`.
    pub(super) fn while_check(&mut self, c: &Counting<'a>, plan: &Plan<'a>, slow: Block) {
        let now = self.use_var(c.var)[0];
        // La condizione l'ha appena calcolato, senza trap.
        let bound = self.wrapped(c.bound, c.var, now);
        let bound = match (c.equal, c.up) {
            (true, _) => bound,
            // `v < bound`, o `v > bound`: non va in overflow.
            (false, up) => self.b.ins().iadd_imm_s(bound, if up { -1 } else { 1 }),
        };
        if !matches!(c.step.kind, TKind::Int(_)) {
            let step = self.at(c.step, c.var, now, slow, &mut HashMap::new()).0;
            let back = self.b.ins().icmp_imm_s(IntCC::SignedLessThan, step, 0);
            self.give_up(back, slow);
        }
        let ends = if c.up { [now, bound] } else { [bound, now] };
        self.check_plan(plan, c.var, ends, slow);
    }

    /// Prova il piano per `v` in `lo..=last`, con `lo <= last`.
    fn check_plan(&mut self, plan: &Plan<'a>, v: usize, [lo, last]: [Value; 2], slow: Block) {
        // Le parti che non dipendono da `v` si calcolano una volta sola.
        let mut fixed = HashMap::new();
        // L'ordine è quello di `interval::Proof`: ogni prova conta sulle precedenti.
        for (at, is_last) in [(last, true), (lo, false)] {
            for &(array, index) in &plan.distinct {
                let known = self.proof(array, index);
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
            if !self.shared.known.sums.contains(&(e as *const TExpr)) {
                self.at(e, v, last, slow, &mut fixed);
                self.at(e, v, lo, slow, &mut fixed);
            }
        }
        for &(array, index) in &plan.picked {
            let i = self.scalar(index);
            let len = self.length(array);
            let out = self.b.ins().icmp(IntCC::UnsignedGreaterThanOrEqual, i, len);
            self.give_up(out, slow);
        }
        for c in &plan.counted {
            // Parte nei limiti e, cresciuto in tutti i giri, ci resta.
            let i = self.scalar(c.index);
            let len = self.length(c.array);
            let out = self.b.ins().icmp(IntCC::UnsignedGreaterThanOrEqual, i, len);
            self.give_up(out, slow);
            // Se parte con il ciclo, all'ultimo giro è al più dove è il ciclo.
            let together = i == lo
                || self
                    .const_of(i)
                    .is_some_and(|k| self.const_of(lo) == Some(k));
            let far = if c.step == 1 && together {
                last
            } else {
                let turns = self.quiet_op(BinOp::Sub, last, lo, slow);
                let step = self.int(c.step);
                let far = self.quiet_op(BinOp::Mul, turns, step, slow);
                self.quiet_op(BinOp::Add, i, far, slow)
            };
            let more = self.int(if c.early { 0 } else { c.step });
            let far = self.quiet_op(BinOp::Add, far, more, slow);
            let out = self
                .b
                .ins()
                .icmp(IntCC::UnsignedGreaterThanOrEqual, far, len);
            self.give_up(out, slow);
        }
    }

    fn proof(&self, array: usize, index: &TExpr) -> interval::Proof {
        let at = (array, index as *const TExpr);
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
        // Un solo predecessore: le variabili restano gli stessi valori.
        self.b.seal_block(go_on);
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
        let loose = plan.picked.iter().map(|p| p.1);
        let loose = loose.chain(plan.counted.iter().map(|c| c.index));
        let loose = loose.chain(plan.aliased.iter().copied());
        self.exact
            .extend(plan.steps.iter().map(|&e| e as *const TExpr));
        for index in plan.accesses.iter().map(|a| a.1).chain(loose) {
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
