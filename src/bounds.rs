//! La versione veloce per numeri piccoli (`docs/controlli.md`, parte A).
//!
//! All'ingresso di un ciclo interno si controlla che variabile, invarianti e
//! lunghezze stiano in `0..=2^k`: con quegli intervalli molti conti non possono
//! andare in overflow, e in una copia del corpo perdono il controllo. Se la
//! condizione non vale si esegue la copia di sempre, con i suoi trap. Lo stesso
//! per le funzioni di soli `let`, `return` e aritmetica, che hanno una gemella.

use std::collections::{BTreeMap, HashMap, HashSet};

use super::*;

/// Sotto `2^20` la condizione fallirebbe troppo spesso: si rinuncia. Sopra
/// `2^40` non serve.
const MIN_K: u32 = 20;
const MAX_K: u32 = 40;

/// Intervallo di un `i64`, estremi compresi.
type Range = (i64, i64);

/// Una copia del ciclo si fa solo se toglie almeno tanti controlli; una chiamata
/// alla gemella ne vale due.
const WORTH: usize = 2;

/// Che cosa emettere al posto di un'operazione con il controllo.
#[derive(Clone, Copy)]
pub(super) enum Free {
    /// `+ - *` senza overflow.
    Plain,
    /// `x / 2^m` con `x >= 0`.
    Shift(i64),
    /// `x % 2^m` con `x >= 0`: la maschera.
    Mask(i64),
    /// `x % d` con `0 <= x < d`.
    Same,
    /// `x / d` con `0 <= x < d`.
    Zero,
    /// `x % d` con `0 <= x < 2 * d`: al più una sottrazione.
    Once(i64),
    /// `/` o `%`: quali controlli restano, se nessuno dei due è negativo e se
    /// stanno in 32 bit.
    Divide {
        zero: bool,
        min: bool,
        unsigned: bool,
        narrow: bool,
    },
}

impl Free {
    /// Quanto costa: fra due modi giusti si prende il più basso.
    fn cost(self) -> u32 {
        match self {
            Free::Same | Free::Zero => 0,
            Free::Shift(_) | Free::Mask(_) | Free::Plain => 1,
            Free::Once(_) => 2,
            Free::Divide {
                zero,
                min,
                unsigned,
                narrow,
            } => {
                3 + 4 * (u32::from(zero) + u32::from(min)) + 2
                    - u32::from(unsigned)
                    - u32::from(narrow)
            }
        }
    }

    /// Il migliore dei due, se ce n'è uno.
    pub(super) fn best(a: Option<Free>, b: Option<Free>) -> Option<Free> {
        match (a, b) {
            (Some(a), Some(b)) if b.cost() < a.cost() => Some(b),
            (a, b) => a.or(b),
        }
    }
}

/// Ciò che deve stare in `0..=2^k` perché i conti siano liberi.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub(super) enum Source {
    /// La variabile del ciclo: `lo >= 0` ed `end <= 2^k`.
    Loop,
    Var(usize),
    /// La lunghezza di un array o di un testo.
    Len(usize),
}

/// Una funzione senza controlli, per argomenti interi in `0..=2^k`.
pub(super) struct Twin {
    /// Il suo posto fra le funzioni dichiarate.
    pub(super) id: usize,
    pub(super) k: u32,
    pub(super) free: HashMap<(*const TExpr, usize), Free>,
}

/// Il piano della copia veloce di un ciclo.
#[derive(Default)]
pub(super) struct Fast {
    pub(super) free: HashMap<(*const TExpr, usize), Free>,
    /// Le chiamate che vanno alla gemella.
    pub(super) calls: HashSet<*const TExpr>,
    /// Le condizioni all'ingresso, nell'ordine in cui si controllano.
    pub(super) limits: BTreeMap<Source, u32>,
}

struct Scan<'a, 'x> {
    f: &'a TFunc,
    /// La variabile del ciclo; nessuna nel corpo di una gemella.
    var: Option<usize>,
    moving: &'x HashSet<usize>,
    /// I `let` del corpo mai riassegnati, con il loro valore.
    lets: HashMap<usize, &'a TExpr>,
    /// Ciò che si sa di un `let`, per `k`: senza, una catena di `let` che si
    /// richiamano due volte costerebbe un tempo esponenziale.
    known: HashMap<(usize, u32), (Option<Range>, Vec<Source>)>,
}

fn int(e: &TExpr) -> bool {
    e.ty == Some(Type::Scalar(Scalar::I64))
}

fn fits(lo: i128, hi: i128) -> Option<Range> {
    Some((i64::try_from(lo).ok()?, i64::try_from(hi).ok()?))
}

/// `x op y` con `x` in `a` e `y` in `b`: l'intervallo del risultato e, se si può,
/// il modo di calcolarlo senza controlli.
fn step(
    op: BinOp,
    a: Option<Range>,
    rhs: &TExpr,
    b: Option<Range>,
) -> (Option<Range>, Option<Free>) {
    let literal = match rhs.kind {
        TKind::Int(d) => Some(d),
        _ => None,
    };
    match op {
        BinOp::Add | BinOp::Sub | BinOp::Mul => {
            let (Some(a), Some(b)) = (a, b) else {
                return (None, None);
            };
            let (al, ah) = (i128::from(a.0), i128::from(a.1));
            let (bl, bh) = (i128::from(b.0), i128::from(b.1));
            let r = match op {
                BinOp::Add => fits(al + bl, ah + bh),
                BinOp::Sub => fits(al - bh, ah - bl),
                _ => {
                    let all = [al * bl, al * bh, ah * bl, ah * bh];
                    let lo = all.iter().copied().min().expect("quattro valori");
                    let hi = all.iter().copied().max().expect("quattro valori");
                    fits(lo, hi)
                }
            };
            (r, r.map(|_| Free::Plain))
        }
        BinOp::Div | BinOp::Rem => {
            let known =
                |r: Option<Range>| r.map_or(interval::FULL, |(lo, hi)| interval::Range { lo, hi });
            if literal.is_some_and(|d| d <= 0) {
                return (None, None);
            }
            let (r, free) = interval::divide(op, known(a), known(b), literal);
            // Un divisore letterale non ha controlli: per il solo segno, tranne con
            // una potenza di due, una copia non conviene.
            let free = free
                .filter(|f| literal.is_none() || !matches!(f, Free::Divide { .. } | Free::Once(_)));
            ((r != interval::FULL).then_some((r.lo, r.hi)), free)
        }
        _ => (None, None),
    }
}

impl<'a> Scan<'a, '_> {
    /// L'intervallo di `e` se ogni sorgente sta in `0..=2^k`, e le sorgenti usate.
    fn range(&mut self, e: &'a TExpr, k: u32, uses: &mut Vec<Source>) -> Option<Range> {
        let limit = (0, 1i64 << k);
        match &e.kind {
            TKind::Int(v) => Some((*v, *v)),
            TKind::Var(x) if Some(*x) == self.var => {
                uses.push(Source::Loop);
                Some(limit)
            }
            TKind::Var(x) if self.lets.contains_key(x) => {
                if !self.known.contains_key(&(*x, k)) {
                    let mut own = Vec::new();
                    let r = self.range(self.lets[x], k, &mut own);
                    own.sort();
                    own.dedup();
                    self.known.insert((*x, k), (r, own));
                }
                let (r, own) = &self.known[&(*x, k)];
                uses.extend_from_slice(own);
                *r
            }
            TKind::Var(x) => {
                let fixed =
                    !self.moving.contains(x) && self.f.locals[*x] == Type::Scalar(Scalar::I64);
                fixed.then(|| {
                    uses.push(Source::Var(*x));
                    limit
                })
            }
            TKind::Builtin(Builtin::Len, args) => match args[0].kind {
                TKind::Var(a) if !self.moving.contains(&a) => {
                    uses.push(Source::Len(a));
                    Some(limit)
                }
                _ => None,
            },
            TKind::Chain(first, rest) if int(e) && int(first) => {
                let mut acc = self.range(first, k, uses);
                for (op, _, x) in rest {
                    let b = self.range(x, k, uses);
                    acc = step(*op, acc, x, b).0;
                }
                acc
            }
            _ => None,
        }
    }

    /// Le operazioni libere di una catena su `i64` quando le sorgenti stanno in
    /// `0..=2^k`, ciascuna con le sorgenti da cui dipende.
    fn chain(&mut self, e: &'a TExpr, k: u32) -> Vec<(usize, Free, Vec<Source>)> {
        let TKind::Chain(first, rest) = &e.kind else {
            return Vec::new();
        };
        let mut uses = Vec::new();
        let mut acc = self.range(first, k, &mut uses);
        let mut out = Vec::new();
        for (i, (op, _, x)) in rest.iter().enumerate() {
            let b = self.range(x, k, &mut uses);
            let (next, free) = step(*op, acc, x, b);
            if let Some(free) = free {
                out.push((i, free, uses.clone()));
            }
            acc = next;
        }
        out
    }

    /// Di ogni operazione di `e` che può perdere il controllo, il `k` più grande.
    fn best(&mut self, e: &'a TExpr) -> Vec<(usize, u32, Free, Vec<Source>)> {
        let mut out: Vec<(usize, u32, Free, Vec<Source>)> = Vec::new();
        // Se a `MIN_K` non c'è niente di libero, non ce n'è nemmeno più su.
        let least = self.chain(e, MIN_K).len();
        for k in (MIN_K..=MAX_K).rev() {
            if out.len() == least {
                break;
            }
            for (i, free, uses) in self.chain(e, k) {
                if !out.iter().any(|o| o.0 == i) {
                    out.push((i, k, free, uses));
                }
            }
        }
        out
    }

    /// Il `k` più grande per cui tutti gli argomenti interi di una chiamata stanno
    /// in `0..=2^most`.
    fn call(&mut self, args: &'a [TExpr], most: u32) -> Option<(u32, Vec<Source>)> {
        (MIN_K..=MAX_K).rev().find_map(|k| {
            let mut uses = Vec::new();
            let inside = args.iter().filter(|a| int(a)).all(|a| {
                self.range(a, k, &mut uses)
                    .is_some_and(|r| r.0 >= 0 && r.1 <= 1i64 << most)
            });
            inside.then_some((k, uses))
        })
    }
}

/// Le variabili che nel blocco ricevono un valore dopo la dichiarazione.
fn reassigned(block: &[TStmt], out: &mut HashSet<usize>) {
    for s in block {
        let element = match s {
            TStmt::Store { place, .. } if place.has_index() => place.var(),
            _ => None,
        };
        s.accesses(&mut |v, access, _| {
            let same = access == Access::Write && Some(v) == element;
            if access != Access::Read && !same {
                out.insert(v);
            }
        });
        s.each_block(&mut |b| reassigned(b, out));
    }
}

fn lets<'a>(block: &'a [TStmt], fixed: &HashSet<usize>, out: &mut HashMap<usize, &'a TExpr>) {
    for s in block {
        if let TStmt::Let(v, e) = s {
            if !fixed.contains(v) && int(e) {
                out.insert(*v, e);
            }
        }
        s.each_block(&mut |b| lets(b, fixed, out));
    }
}

/// Le operazioni che si sanno già fare per tutto il programma.
type Known = HashMap<(*const TExpr, usize), Free>;

/// Vero se `free` fa meglio di ciò che si sa già.
fn gains(known: &Known, at: (*const TExpr, usize), free: Free) -> bool {
    known.get(&at).is_none_or(|k| free.cost() < k.cost())
}

/// Vero se la funzione non ha cicli né chiamate: integrata, costa poco.
fn leaf(f: &TFunc) -> bool {
    let mut calls = false;
    group::exprs(&f.body, &mut |e| {
        calls |= matches!(e.kind, TKind::Call(..) | TKind::Extern(_))
    });
    !calls && !group::has_loop(&f.body)
}

/// Il piano per il corpo di `for var in ..`; `proven` sono i conti che il
/// controllo raggruppato ha già liberato. `None` se non si toglie niente.
pub(super) fn plan<'a>(
    funcs: &[TFunc],
    f: &'a TFunc,
    var: usize,
    body: &'a [TStmt],
    proven: &HashSet<*const TExpr>,
    twins: &BTreeMap<usize, Twin>,
    known: &Known,
    skip: &dyn Fn(&TExpr) -> bool,
) -> Option<Fast> {
    let mut nodes = 0;
    group::exprs(body, &mut |_| nodes += 1);
    if group::has_loop(body) || nodes > group::MAX_NODES {
        return None;
    }
    // Un corpo che chiama funzioni con cicli o altre chiamate passa il tempo lì:
    // copiarlo costa codice e, misurato su una ricorsione, anche tempo.
    let mut heavy = false;
    group::exprs(body, &mut |e| {
        if let TKind::Call(g, _) = e.kind {
            heavy |= !leaf(&funcs[g]);
        }
    });
    if heavy {
        return None;
    }
    let mut moving = HashSet::new();
    group::altered(funcs, body, &mut moving);
    let mut assigned = HashSet::new();
    reassigned(body, &mut assigned);
    let mut own = HashMap::new();
    lets(body, &assigned, &mut own);
    let mut scan = Scan {
        f,
        var: Some(var),
        moving: &moving,
        lets: own,
        known: HashMap::new(),
    };
    let mut fast = Fast::default();
    let mut all = Vec::new();
    group::exprs(body, &mut |e| all.push(e));
    for e in all {
        let at = e as *const TExpr;
        match &e.kind {
            TKind::Chain(first, _) if int(first) && !proven.contains(&at) && !skip(e) => {
                for (i, k, free, uses) in scan.best(e) {
                    if !uses.is_empty() && gains(known, (at, i), free) {
                        fast.free.insert((at, i), free);
                        fast.limit(&uses, k);
                    }
                }
            }
            TKind::Call(g, args) => {
                if let Some(twin) = twins.get(g) {
                    if let Some((k, uses)) = scan.call(args, twin.k) {
                        fast.calls.insert(at);
                        fast.limit(&uses, k);
                    }
                }
            }
            _ => {}
        }
    }
    (fast.free.len() + WORTH * fast.calls.len() >= WORTH).then_some(fast)
}

impl Fast {
    fn limit(&mut self, uses: &[Source], k: u32) {
        for &source in uses {
            let most = self.limits.entry(source).or_insert(k);
            *most = (*most).min(k);
        }
    }
}

/// Vero per le espressioni che una gemella può contenere.
fn plain(e: &TExpr) -> bool {
    let mut yes = match &e.kind {
        TKind::Int(_) | TKind::Float(_) | TKind::Bool(_) | TKind::Var(_) => true,
        TKind::Neg(_) | TKind::Not(_) | TKind::Chain(..) => true,
        TKind::Builtin(b, _) => matches!(
            b,
            Builtin::ToF64
                | Builtin::ToI64
                | Builtin::Sqrt
                | Builtin::Abs
                | Builtin::Min
                | Builtin::Max
        ),
        _ => false,
    };
    yes &= matches!(e.ty, Some(Type::Scalar(_)));
    e.each_child(&mut |c| yes &= plain(c));
    yes
}

/// La gemella di `f`, se ha la forma ammessa e perde almeno un controllo.
fn twin(f: &TFunc, known: &Known) -> Option<Twin> {
    let scalar = |t: &Type| matches!(t, Type::Scalar(_));
    let simple = f.locals.iter().all(scalar)
        && f.ret.is_some_and(|t| scalar(&t))
        && f.muts.iter().all(|m| !m)
        && f.owns.iter().all(|o| !o)
        && f.body.iter().all(|s| match s {
            TStmt::Let(_, e) | TStmt::Return(Some(e)) => plain(e),
            _ => false,
        });
    let mut nodes = 0;
    group::exprs(&f.body, &mut |_| nodes += 1);
    if !simple || nodes > group::MAX_NODES {
        return None;
    }
    // Parametri `i64` mai riassegnati: sono le sorgenti.
    let moving = f
        .body
        .iter()
        .filter_map(|s| match s {
            TStmt::Let(v, _) => Some(*v),
            _ => None,
        })
        .collect();
    let mut own = HashMap::new();
    lets(&f.body, &HashSet::new(), &mut own);
    let mut scan = Scan {
        f,
        var: None,
        moving: &moving,
        lets: own,
        known: HashMap::new(),
    };
    let mut chains = Vec::new();
    group::exprs(&f.body, &mut |e| {
        if matches!(&e.kind, TKind::Chain(first, _) if int(first)) {
            chains.push(e);
        }
    });
    let mut free = HashMap::new();
    let mut most = MAX_K;
    let mut useful = false;
    for e in chains {
        for (i, k, kind, uses) in scan.best(e) {
            let at = (e as *const TExpr, i);
            if !gains(known, at, kind) {
                continue;
            }
            free.insert(at, kind);
            if !uses.is_empty() {
                most = most.min(k);
                useful = true;
            }
        }
    }
    useful.then_some(Twin {
        id: 0,
        k: most,
        free,
    })
}

/// Le gemelle delle funzioni chiamate dentro un `for`, con il loro posto fra le
/// funzioni dichiarate.
pub(super) fn twins(p: &TProgram, known: &Known) -> BTreeMap<usize, Twin> {
    fn called(block: &[TStmt], inside: bool, out: &mut HashSet<usize>) {
        for s in block {
            let inside = inside || matches!(s, TStmt::For { .. });
            if inside {
                s.each_expr(&mut |e| {
                    group::visit(e, &mut |x| {
                        if let TKind::Call(g, _) = x.kind {
                            out.insert(g);
                        }
                    })
                });
            }
            s.each_block(&mut |b| called(b, inside, out));
        }
    }
    let mut wanted = HashSet::new();
    for f in &p.funcs {
        called(&f.body, false, &mut wanted);
    }
    let mut out: BTreeMap<usize, Twin> = (0..p.funcs.len())
        .filter(|i| wanted.contains(i))
        .filter_map(|i| Some((i, twin(&p.funcs[i], known)?)))
        .collect();
    for (n, t) in out.values_mut().enumerate() {
        t.id = p.funcs.len() + n;
    }
    out
}

impl<'a> Gen<'a, '_> {
    /// La copia veloce di un ciclo, se toglie qualcosa.
    pub(super) fn fast_plan(&self, var: usize, body: &'a [TStmt]) -> Option<Fast> {
        if !self.shared.opt || self.shared.fast_copies >= group::MAX_COPIES {
            return None;
        }
        // Ciò che è già senza controllo non giustifica una copia.
        let skip = |e: &TExpr| self.counter_step(e).is_some() || self.safe_linear(e).is_some();
        let funcs = &self.p.funcs;
        plan(
            funcs,
            self.f,
            var,
            body,
            &self.exact,
            &self.shared.twins,
            &self.shared.known.ops,
            &skip,
        )
    }

    /// Vero se le condizioni su estremi costanti possono valere.
    pub(super) fn can_hold(&self, fast: &Fast, lo: Value, end: Value) -> bool {
        fast.limits.get(&Source::Loop).is_none_or(|&k| {
            self.const_of(lo).is_none_or(|a| a >= 0)
                && self.const_of(end).is_none_or(|b| b <= 1 << k)
        })
    }

    /// Le condizioni d'ingresso: alla prima che manca si salta a `other`.
    pub(super) fn check_limits(&mut self, fast: &Fast, lo: Value, end: Value, other: Block) {
        for (&source, &k) in &fast.limits {
            let most = 1i64 << k;
            let value = match source {
                Source::Loop => {
                    if self.const_of(lo).is_none() {
                        let out = self.b.ins().icmp_imm_s(IntCC::SignedLessThan, lo, 0);
                        self.give_up(out, other);
                    }
                    if self.const_of(end).is_none() {
                        let out = self.b.ins().icmp_imm_s(IntCC::SignedGreaterThan, end, most);
                        self.give_up(out, other);
                    }
                    continue;
                }
                Source::Var(v) => self.use_var(v)[0],
                Source::Len(a) => self.length(a),
            };
            match self.const_of(value) {
                Some(x) if (0..=most).contains(&x) => {}
                // `0 <= x <= most` in un solo confronto senza segno.
                _ => {
                    let out = self
                        .b
                        .ins()
                        .icmp_imm_u(IntCC::UnsignedGreaterThan, value, most);
                    self.give_up(out, other);
                }
            }
        }
    }

    /// Un'operazione che gli intervalli hanno liberato dal controllo.
    pub(super) fn free_op(&mut self, free: Free, op: BinOp, a: Value, b: Value, pos: u32) -> Value {
        match free {
            Free::Plain => {
                let r = match op {
                    BinOp::Add => self.b.ins().iadd(a, b),
                    BinOp::Sub => self.b.ins().isub(a, b),
                    _ => self.b.ins().imul(a, b),
                };
                self.shared.hints.nsw.insert(r);
                r
            }
            Free::Shift(0) => a,
            Free::Shift(m) => self.b.ins().ushr_imm_u(a, m),
            Free::Mask(mask) => self.b.ins().band_imm_s(a, mask),
            Free::Same => a,
            Free::Zero => self.int(0),
            Free::Once(d) => {
                let less = self.b.ins().iadd_imm_s(a, -d);
                self.shared.hints.nsw.insert(less);
                let big = self
                    .b
                    .ins()
                    .icmp_imm_s(IntCC::SignedGreaterThanOrEqual, a, d);
                let r = self.b.ins().select(big, less, a);
                self.shared.hints.unpredictable.insert(r);
                r
            }
            Free::Divide {
                zero,
                min,
                unsigned,
                narrow,
            } => {
                if zero {
                    let zero = self.b.ins().icmp_imm_s(IntCC::Equal, b, 0);
                    self.trap_if(zero, T_DIV_ZERO, pos);
                }
                if min {
                    let min = self.b.ins().icmp_imm_s(IntCC::Equal, a, i64::MIN);
                    let neg = self.b.ins().icmp_imm_s(IntCC::Equal, b, -1);
                    let both = self.b.ins().band(min, neg);
                    self.trap_if(both, T_OVERFLOW, pos);
                }
                let (a, b) = if narrow {
                    let a = self.b.ins().ireduce(types::I32, a);
                    (a, self.b.ins().ireduce(types::I32, b))
                } else {
                    (a, b)
                };
                let r = match (op, unsigned) {
                    (BinOp::Div, true) => self.b.ins().udiv(a, b),
                    (BinOp::Div, false) => self.b.ins().sdiv(a, b),
                    (_, true) => self.b.ins().urem(a, b),
                    (_, false) => self.b.ins().srem(a, b),
                };
                if narrow {
                    self.b.ins().uextend(types::I64, r)
                } else {
                    r
                }
            }
        }
    }
}
