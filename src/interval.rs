//! Gli intervalli degli `i64` di tutto il programma, calcolati una volta prima di
//! generare il codice.
//!
//! Di ogni variabile di ogni funzione si tiene l'intervallo che contiene ogni suo
//! valore, dovunque; di un array, di una struct o di un `enum` quello di tutti
//! gli `i64` che ci stanno dentro, a qualsiasi profondità. Le chiamate portano gli
//! intervalli degli argomenti nei parametri e quelli dei risultati indietro. Dentro
//! una funzione si segue il controllo: `if`, `while`, `for`, i controlli già
//! passati (`a[i]` riuscito dice `0 <= i`) restringono gli scalari fino alla
//! prossima assegnazione. Un conto che esce da un `i64` va in trap, quindi ciò che
//! prosegue sta sempre in un `i64`: un contatore che parte da zero e cresce non è
//! mai negativo.
//!
//! Si parte da insiemi vuoti e si cresce fino a un punto fisso, allargando a soglie
//! fisse ciò che continua a crescere; poi si restringe. L'ultimo giro controlla che
//! il risultato contenga davvero ciò che il programma ci scrive: solo allora i
//! fatti valgono, altrimenti non se ne usa nessuno.

use std::collections::{HashMap, HashSet};

use super::bounds::Free;
use super::*;

/// Più lungo di così non può essere né un array né un testo: non sta in memoria.
const LENGTH: i64 = 1 << 48;
const WORD: i128 = 1 << 64;
/// Una distanza che porta fuori da un `i64` chiunque parta da dentro.
const FAR: i128 = 1 << 80;

/// Cambiamenti di una cella prima di allargarla.
const PATIENCE: u8 = 3;
/// Espressioni visitate e variabili copiate oltre le quali si rinuncia: una parte
/// fissa e tante per ogni espressione del programma, così il costo resta lineare.
const WORK: usize = 300_000;
const WORK_EACH: usize = 40;

/// Un intervallo di `i64`, estremi compresi; vuoto se `lo > hi`.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) struct Range {
    pub(super) lo: i64,
    pub(super) hi: i64,
}

const EMPTY: Range = Range {
    lo: i64::MAX,
    hi: i64::MIN,
};
pub(super) const FULL: Range = Range {
    lo: i64::MIN,
    hi: i64::MAX,
};
const LENGTHS: Range = Range { lo: 0, hi: LENGTH };

fn range(lo: i64, hi: i64) -> Range {
    if lo > hi {
        EMPTY
    } else {
        Range { lo, hi }
    }
}

/// La parte di `lo..=hi` che sta in un `i64`: il resto va in trap.
fn clip(lo: i128, hi: i128) -> Range {
    let (min, max) = (i128::from(i64::MIN), i128::from(i64::MAX));
    if lo > max || hi < min || lo > hi {
        return EMPTY;
    }
    Range {
        lo: lo.max(min) as i64,
        hi: hi.min(max) as i64,
    }
}

impl Range {
    fn is_empty(self) -> bool {
        self.lo > self.hi
    }

    fn hull(self, other: Range) -> Range {
        Range {
            lo: self.lo.min(other.lo),
            hi: self.hi.max(other.hi),
        }
    }

    fn meet(self, other: Range) -> Range {
        range(self.lo.max(other.lo), self.hi.min(other.hi))
    }

    fn inside(self, other: Range) -> bool {
        self.is_empty() || (other.lo <= self.lo && self.hi <= other.hi)
    }

    fn wide(self) -> (i128, i128) {
        (i128::from(self.lo), i128::from(self.hi))
    }

    /// Le soglie a cui si ferma ciò che continua a crescere.
    fn widen(self, old: Range) -> Range {
        const STOPS: [i64; 9] = [
            0,
            1 << 8,
            1 << 16,
            1 << 32,
            1 << 40,
            1 << 48,
            1 << 53,
            1 << 62,
            i64::MAX,
        ];
        let hi = if self.hi > old.hi {
            STOPS
                .into_iter()
                .find(|&s| s >= self.hi)
                .unwrap_or(i64::MAX)
        } else {
            self.hi
        };
        let lo = if self.lo < old.lo {
            STOPS
                .into_iter()
                .map(|s| if s == i64::MAX { i64::MIN } else { -s })
                .find(|&s| s <= self.lo)
                .unwrap_or(i64::MIN)
        } else {
            self.lo
        };
        Range { lo, hi }
    }
}

/// Il risultato esatto di `a op b` per `+ - *`, senza limiti.
fn exact(op: BinOp, a: Range, b: Range) -> (i128, i128) {
    let ((al, ah), (bl, bh)) = (a.wide(), b.wide());
    match op {
        BinOp::Add => (al + bl, ah + bh),
        BinOp::Sub => (al - bh, ah - bl),
        _ => {
            let all = [al * bl, al * bh, ah * bl, ah * bh];
            let lo = all.into_iter().fold(i128::MAX, i128::min);
            let hi = all.into_iter().fold(i128::MIN, i128::max);
            (lo, hi)
        }
    }
}

/// `x / y` o `x % y`: l'intervallo del risultato e come calcolarlo. `literal` è il
/// divisore scritto nel programma: con uno positivo il codice normale non ha
/// comunque controlli.
pub(super) fn divide(op: BinOp, a: Range, b: Range, literal: Option<i64>) -> (Range, Option<Free>) {
    if a.is_empty() || b.is_empty() {
        return (EMPTY, None);
    }
    let ((al, ah), (bl, bh)) = (a.wide(), b.wide());
    let result = if op == BinOp::Div {
        if bl > 0 {
            let all = [al / bl, al / bh, ah / bl, ah / bh];
            let lo = all.into_iter().fold(i128::MAX, i128::min);
            clip(lo, all.into_iter().fold(i128::MIN, i128::max))
        } else {
            let most = al.abs().max(ah.abs());
            clip(-most, most)
        }
    } else if bl > 0 && al >= 0 && ah < bl {
        a
    } else {
        // Il resto ha il segno di `x` ed è più piccolo del divisore.
        let most = (bl.abs().max(bh.abs()) - 1).max(0);
        let lo = if al >= 0 { 0 } else { al.max(-most) };
        let hi = if ah <= 0 { 0 } else { ah.min(most) };
        clip(lo, hi)
    };
    if literal.is_some_and(|d| d <= 0) {
        return (result, None);
    }
    let unsigned = al >= 0 && bl >= 0;
    let small = |x: i128| x < 1 << 32;
    if let Some(d) = literal {
        if !unsigned {
            return (result, None);
        }
        let wide = i128::from(d);
        let free = match op {
            BinOp::Div if ah < wide => Free::Zero,
            BinOp::Div if d & (d - 1) == 0 => Free::Shift(i64::from(d.trailing_zeros())),
            BinOp::Rem if ah < wide => Free::Same,
            BinOp::Rem if d & (d - 1) == 0 => Free::Mask(d - 1),
            BinOp::Rem if ah < 2 * wide => Free::Once(d),
            _ => Free::Divide {
                zero: false,
                min: false,
                unsigned,
                narrow: small(ah) && small(wide),
            },
        };
        return (result, Some(free));
    }
    let free = Free::Divide {
        zero: bl <= 0 && bh >= 0,
        min: a.lo == i64::MIN && bl <= -1 && bh >= -1,
        unsigned,
        narrow: unsigned && small(ah) && small(bh),
    };
    let useful = !matches!(
        free,
        Free::Divide {
            zero: true,
            min: true,
            ..
        }
    );
    (result, useful.then_some(free))
}

fn apply(op: BinOp, a: Range, b: Range, literal: Option<i64>) -> (Range, Option<Free>) {
    if a.is_empty() || b.is_empty() {
        return (EMPTY, None);
    }
    match op {
        BinOp::Add | BinOp::Sub | BinOp::Mul => {
            let (lo, hi) = exact(op, a, b);
            let r = clip(lo, hi);
            let fits = r.wide() == (lo, hi);
            (r, fits.then_some(Free::Plain))
        }
        BinOp::Div | BinOp::Rem => divide(op, a, b, literal),
        _ => (FULL, None),
    }
}

/// Vero se nessun numero di `lo..=hi`, preso modulo `2^64`, è un indice valido.
fn never_index(lo: i128, hi: i128) -> bool {
    let turn = lo.div_euclid(WORD) * WORD;
    lo - turn >= i128::from(LENGTH) && hi - turn < WORD
}

/// Un'operazione che può traboccare: il suo posto e il risultato esatto.
type Open = (usize, i128, i128);

/// Vero se, quando una delle operazioni `open` di una catena trabocca, il risultato
/// finale modulo `2^64` non è mai un indice valido. `ranges` sono gli operandi.
fn far(rest: &[(BinOp, u32, TExpr)], ranges: &[Range], open: &[Open]) -> bool {
    let Some(&(from, ..)) = open.first() else {
        return true;
    };
    let sums = |x: &(BinOp, u32, TExpr)| matches!(x.0, BinOp::Add | BinOp::Sub);
    if !rest[from + 1..].iter().all(sums) {
        return false;
    }
    open.iter().all(|&(n, lo, hi)| {
        // Ciò che si somma dopo.
        let (mut l, mut h) = (0, 0);
        for ((op, ..), r) in rest.iter().zip(ranges).skip(n + 1) {
            let (a, b) = r.wide();
            if *op == BinOp::Add {
                (l, h) = (l + a, h + b);
            } else {
                (l, h) = (l - b, h - a);
            }
        }
        let (min, max) = (i128::from(i64::MIN), i128::from(i64::MAX));
        (hi <= max || never_index(max + 1 + l, hi + h))
            && (lo >= min || never_index(lo + l, min - 1 + h))
    })
}

/// Come provare, all'ingresso di un ciclo, un conto per tutti i giri. Prima si provano
/// gli indici all'ultimo giro, nell'ordine; poi al primo; poi i conti che non sono
/// indici. Ogni limite passato dice qualcosa a chi viene dopo.
#[derive(Clone, Copy, Default)]
pub(super) struct Proof {
    /// All'ultimo giro e al primo: basta il limite, senza guardare gli overflow.
    pub(super) last: bool,
    pub(super) first: bool,
    /// Il primo giro è nei limiti se lo è l'ultimo.
    pub(super) rising: bool,
}

/// Che cosa si sa di un conto in un punto.
struct Entry {
    /// Nessuna operazione può traboccare.
    exact: bool,
    /// Se una trabocca il risultato non è un indice.
    plain: bool,
    /// Somme e prodotti di numeri mai negativi: non scende mai mentre `v` sale.
    rising: bool,
}

/// Ciò che la generazione del codice usa.
#[derive(Default)]
pub(super) struct Known {
    /// Di ogni operazione, come farla senza controllo: `(espressione, posto)`. Per
    /// `-x`, `abs(x)` e gli spostamenti il posto è 0.
    pub(super) ops: HashMap<(*const TExpr, usize), Free>,
    /// Indici le cui somme si possono controllare insieme al limite: se una va in
    /// overflow, il risultato non è mai un indice valido.
    pub(super) fused: HashSet<*const TExpr>,
    /// Dove si calcola un'espressione lineare in una sola variabile, l'intervallo
    /// della variabile.
    pub(super) vars: HashMap<*const TExpr, Range>,
    /// Gli indici che `group` prova prima di un ciclo, ognuno con il suo array: con
    /// `let x = i * 8` la stessa espressione è l'indice di `a[x]` e di `b[x]`, e la
    /// prova di `b` conta sul limite di `a`, già passato. Quella di `a` no.
    pub(super) proofs: HashMap<(usize, *const TExpr), Proof>,
    /// I conti fuori dagli indici che non possono traboccare in nessun giro, dopo
    /// tutte le prove degli indici.
    pub(super) sums: HashSet<*const TExpr>,
}

/// Gli scalari `i64` in un punto della funzione, per numero di variabile.
#[derive(Clone)]
struct Env {
    vars: Vec<Range>,
    /// Qui non si arriva.
    dead: bool,
}

impl Env {
    fn join(&mut self, other: &Env) {
        if other.dead {
            return;
        }
        if self.dead {
            self.clone_from(other);
            return;
        }
        for (a, b) in self.vars.iter_mut().zip(&other.vars) {
            *a = a.hull(*b);
        }
    }
}

struct Analysis<'a> {
    p: &'a TProgram,
    /// Per funzione e variabile, ciò che si legge e ciò che si scrive.
    cells: Vec<Vec<Range>>,
    rets: Vec<Range>,
    reached: Vec<bool>,
    /// Mentre si cresce si scrive in `cells`; poi qui.
    next: Option<(Vec<Vec<Range>>, Vec<Range>)>,
    changes: Vec<Vec<u8>>,
    ret_changes: Vec<u8>,
    dirty: Vec<bool>,
    callers: Vec<HashSet<usize>>,
    /// Le variabili che un ciclo cambia, per istruzione.
    moving: HashMap<*const TStmt, Vec<usize>>,
    known: Known,
    record: bool,
    work: usize,
    /// Il lavoro concesso.
    most: usize,
}

struct Walk<'a, 'x> {
    all: &'x mut Analysis<'a>,
    f: usize,
    func: &'a TFunc,
    env: Env,
    /// Dei cicli aperti, ciò che arriva all'uscita con `break`.
    breaks: Vec<Env>,
    /// Le variabili cambiate da una chiamata nell'istruzione in corso: chi le ha
    /// lette prima non ne sa più niente.
    touched: Vec<usize>,
    /// L'ultima catena calcolata, se le sue somme si possono fondere col limite.
    fusable: Option<*const TExpr>,
}

fn int(t: Option<Type>) -> bool {
    t == Some(Type::Scalar(Scalar::I64))
}

/// I fatti di tutto il programma; nessuno se l'analisi rinuncia.
pub(super) fn analyze(p: &TProgram) -> Known {
    let n = p.funcs.len();
    let mut nodes = 0;
    for f in &p.funcs {
        group::exprs(&f.body, &mut |_| nodes += 1);
    }
    let mut a = Analysis {
        p,
        most: WORK + WORK_EACH * nodes,
        cells: p
            .funcs
            .iter()
            .map(|f| vec![EMPTY; f.locals.len()])
            .collect(),
        rets: vec![EMPTY; n],
        reached: vec![false; n],
        next: None,
        changes: p.funcs.iter().map(|f| vec![0; f.locals.len()]).collect(),
        ret_changes: vec![0; n],
        dirty: vec![false; n],
        callers: vec![HashSet::new(); n],
        moving: HashMap::new(),
        known: Known::default(),
        record: false,
        work: 0,
    };
    a.reached[p.main] = true;
    a.dirty[p.main] = true;
    while a.dirty.contains(&true) {
        for f in 0..n {
            if std::mem::take(&mut a.dirty[f]) {
                a.function(f);
            }
        }
        if a.work > a.most {
            return Known::default();
        }
    }
    // Si restringe: ciò che il programma scrive, letto ciò che si sa.
    for _ in 0..3 {
        let (cells, rets) = a.pass();
        let same = cells == a.cells && rets == a.rets;
        (a.cells, a.rets) = (cells, rets);
        if same {
            break;
        }
        if a.work > a.most {
            return Known::default();
        }
    }
    a.record = true;
    let (cells, rets) = a.pass();
    let holds = cells
        .iter()
        .flatten()
        .zip(a.cells.iter().flatten())
        .chain(rets.iter().zip(&a.rets))
        .all(|(new, old)| new.inside(*old));
    if holds && a.work <= a.most {
        a.known
    } else {
        Known::default()
    }
}

impl<'a> Analysis<'a> {
    /// Un giro su tutte le funzioni raggiunte, che legge `cells` e scrive altrove.
    fn pass(&mut self) -> (Vec<Vec<Range>>, Vec<Range>) {
        let empty = self.cells.iter().map(|c| vec![EMPTY; c.len()]).collect();
        self.next = Some((empty, vec![EMPTY; self.rets.len()]));
        for f in 0..self.p.funcs.len() {
            if self.reached[f] {
                self.function(f);
            }
        }
        self.next.take().expect("appena messo")
    }

    fn function(&mut self, f: usize) {
        let func = &self.p.funcs[f];
        let mut vars = vec![EMPTY; func.locals.len()];
        vars[..func.params].copy_from_slice(&self.cells[f][..func.params]);
        // Un parametro `i64` senza valori: la chiamata non avviene mai.
        let dead = (0..func.params).any(|v| int(Some(func.locals[v])) && vars[v].is_empty());
        let mut walk = Walk {
            f,
            func,
            env: Env { vars, dead },
            breaks: Vec::new(),
            touched: Vec::new(),
            fusable: None,
            all: self,
        };
        walk.block(&func.body);
    }

    fn write(&mut self, f: usize, var: usize, r: Range) {
        if r.is_empty() {
            return;
        }
        if let Some((cells, _)) = &mut self.next {
            cells[f][var] = cells[f][var].hull(r);
            return;
        }
        let old = self.cells[f][var];
        let mut new = old.hull(r);
        if new == old {
            return;
        }
        let changes = &mut self.changes[f][var];
        *changes = changes.saturating_add(1);
        if *changes > PATIENCE {
            new = new.widen(old);
        }
        self.cells[f][var] = new;
        self.dirty[f] = true;
        // Ciò che un parametro `mut` contiene torna a chi chiama.
        if var < self.p.funcs[f].params && self.p.funcs[f].muts[var] {
            self.wake_callers(f);
        }
    }

    fn returns(&mut self, f: usize, r: Range) {
        if r.is_empty() {
            return;
        }
        if let Some((_, rets)) = &mut self.next {
            rets[f] = rets[f].hull(r);
            return;
        }
        let old = self.rets[f];
        let mut new = old.hull(r);
        if new == old {
            return;
        }
        self.ret_changes[f] = self.ret_changes[f].saturating_add(1);
        if self.ret_changes[f] > PATIENCE {
            new = new.widen(old);
        }
        self.rets[f] = new;
        self.wake_callers(f);
    }

    fn wake_callers(&mut self, f: usize) {
        for &c in &self.callers[f] {
            self.dirty[c] = true;
        }
    }
}

impl<'a> Walk<'a, '_> {
    fn is_int(&self, v: usize) -> bool {
        int(Some(self.func.locals[v]))
    }

    /// Ciò che si sa di una variabile qui.
    fn var(&self, v: usize) -> Range {
        if self.is_int(v) {
            self.env.vars[v]
        } else {
            self.all.cells[self.f][v]
        }
    }

    /// Assegna una variabile intera: il valore di prima non c'è più.
    fn set(&mut self, v: usize, r: Range) {
        if self.env.dead {
            return;
        }
        self.all.write(self.f, v, r);
        if self.is_int(v) {
            self.env.vars[v] = r;
        }
    }

    /// Scrive in un posto: se è una variabile intera la sostituisce, altrimenti
    /// aggiunge a ciò che la radice contiene.
    fn set_place(&mut self, p: &Place, r: Range) {
        if let Some(v) = p.var() {
            self.set(v, r);
        }
    }

    fn fork(&mut self) -> Env {
        self.all.work += self.env.vars.len();
        self.env.clone()
    }

    fn free(&mut self, e: &TExpr, at: usize, free: Free) {
        if self.all.record && !self.env.dead {
            self.all.known.ops.insert((e, at), free);
        }
    }

    fn block(&mut self, block: &'a [TStmt]) {
        for s in block {
            // Finito il lavoro concesso si lascia tutto: `analyze` butta il risultato.
            if self.env.dead || self.all.work > self.all.most {
                return;
            }
            self.touched.clear();
            self.stmt(s);
        }
    }

    /// All'inizio di un ciclo ciò che il ciclo cambia può avere ogni suo valore.
    fn enter_loop(&mut self, s: &'a TStmt) {
        let func = self.func;
        self.all.moving.entry(s).or_insert_with(|| {
            let mut out = HashSet::new();
            group::changed(std::slice::from_ref(s), &mut out);
            out.into_iter()
                .filter(|&v| int(Some(func.locals[v])))
                .collect()
        });
        self.widen_moving(s);
        self.breaks.push(Env {
            vars: Vec::new(),
            dead: true,
        });
    }

    fn widen_moving(&mut self, s: &TStmt) {
        let cells = &self.all.cells[self.f];
        for &v in &self.all.moving[&(s as *const TStmt)] {
            self.env.vars[v] = cells[v];
        }
    }

    /// In un ciclo di al più `turns` giri, ciò che cambia solo con `v = v + ...` parte
    /// da `entry` e si sposta al più di `turns` volte la somma dei passi: vale in ogni
    /// punto del corpo e all'uscita.
    fn accumulate(&mut self, body: &'a [TStmt], turns: i128, entry: &Env, out: &mut Env) {
        let mut steps = HashMap::new();
        self.steps(body, 1, &mut steps);
        for (v, step) in steps {
            let Some((down, up)) = step else {
                continue;
            };
            let (lo, hi) = entry.vars[v].wide();
            let (Some(down), Some(up)) = (turns.checked_mul(down), turns.checked_mul(up)) else {
                continue;
            };
            if lo > hi || down < -FAR || up > FAR {
                continue;
            }
            let most = clip(lo + down, hi + up);
            for env in [&mut self.env, &mut *out] {
                env.vars[v] = env.vars[v].meet(most);
            }
        }
    }

    /// Di ogni variabile che il blocco cambia, di quanto al più in giù e in su ogni
    /// volta che lo si esegue, `times` volte; `None` se cambia in altro modo.
    fn steps(
        &mut self,
        block: &'a [TStmt],
        times: i128,
        out: &mut HashMap<usize, Option<(i128, i128)>>,
    ) {
        for s in block {
            self.all.work += 1;
            s.accesses(&mut |v, access, _| {
                let own = matches!(s, TStmt::Assign { var, .. } if *var == v);
                if access != Access::Read && !(own && access == Access::Write) {
                    out.insert(v, None);
                }
            });
            let inner = match s {
                TStmt::Let(v, _) | TStmt::Borrow(v, _) => {
                    out.insert(*v, None);
                    0
                }
                TStmt::Assign { var, value, .. } => {
                    let step = self.step(*var, value).and_then(|(lo, hi)| {
                        let (down, up) = (*out.get(var).unwrap_or(&Some((0, 0))))?;
                        let down = down + lo.min(0).checked_mul(times)?;
                        let up = up + hi.max(0).checked_mul(times)?;
                        (down >= -FAR && up <= FAR).then_some((down, up))
                    });
                    out.insert(*var, step);
                    0
                }
                TStmt::For {
                    var, start, end, ..
                } => {
                    out.insert(*var, None);
                    let (from, to) = (self.anywhere(start), self.anywhere(end));
                    if from.is_empty() || to.is_empty() {
                        0
                    } else {
                        (i128::from(to.hi) - i128::from(from.lo)).max(0)
                    }
                }
                TStmt::ForEach(each) => {
                    out.insert(each.var, None);
                    out.insert(each.source, None);
                    if let Some(i) = each.index {
                        out.insert(i, None);
                    }
                    i128::from(LENGTH)
                }
                TStmt::If(..) | TStmt::Match(_) => 1,
                // Quanti giri, non si sa.
                TStmt::While(..) | TStmt::ParFor(_) => {
                    let mut changed = HashSet::new();
                    group::changed(std::slice::from_ref(s), &mut changed);
                    out.extend(changed.into_iter().map(|v| (v, None)));
                    continue;
                }
                _ => 0,
            };
            // Oltre, un passo qualsiasi porta comunque fuori.
            let times = times.saturating_mul(inner).min(FAR);
            s.each_block(&mut |b| self.steps(b, times, out));
        }
    }

    /// `v = v + a - b`, con `a` e `b` che non leggono `v`: il passo.
    fn step(&self, v: usize, value: &TExpr) -> Option<(i128, i128)> {
        let TKind::Chain(first, rest) = &value.kind else {
            return None;
        };
        if !self.is_int(v) || !matches!(first.kind, TKind::Var(x) if x == v) {
            return None;
        }
        let mut sum = (0, 0);
        for (op, _, x) in rest {
            let (lo, hi) = self.anywhere(x).wide();
            // Ancora senza valori: non si è ancora arrivati qui.
            if lo > hi {
                return Some((0, 0));
            }
            sum = match op {
                BinOp::Add => (sum.0 + lo, sum.1 + hi),
                BinOp::Sub => (sum.0 - hi, sum.1 - lo),
                _ => return None,
            };
            let mut reads = false;
            x.accesses(&mut |r, _, _| reads |= r == v);
            if reads {
                return None;
            }
        }
        Some(sum)
    }

    /// L'intervallo di un'espressione in qualunque punto della funzione.
    fn anywhere(&self, e: &TExpr) -> Range {
        self.look(e, &|v| self.all.cells[self.f][v])
    }

    /// Dopo un ciclo: chi ne esce dalla condizione, `out`, e chi con `break`.
    fn leave_loop(&mut self, out: Env) {
        self.env = out;
        let broken = self.breaks.pop().expect("ciclo aperto");
        self.env.join(&broken);
    }

    fn stmt(&mut self, s: &'a TStmt) {
        match s {
            TStmt::Let(v, e) => {
                let r = self.eval(e);
                self.set(*v, r);
            }
            TStmt::Borrow(v, e) => {
                let r = self.eval(e);
                self.set(*v, r);
                // Un prestito non si modifica; se si potesse, la radice lo vedrebbe.
                if let (TKind::Place(p), false) = (&e.kind, self.is_int(*v)) {
                    if let Some(root) = p.var() {
                        self.set(root, self.var(*v));
                    }
                }
            }
            TStmt::Assign { var, value, .. } => {
                let r = self.eval(value);
                self.set(*var, r);
            }
            TStmt::Store {
                place,
                value,
                hoisted,
            } => {
                for (v, e) in hoisted {
                    let r = self.eval(e);
                    self.set(*v, r);
                }
                let fused = self.place_indices(place).1;
                let r = self.eval(value);
                // Il limite si controlla dopo il valore, l'overflow prima: si
                // possono unire solo se in mezzo non succede niente.
                if self.quiet(value) {
                    self.fuse(fused);
                }
                self.passed(place);
                self.set_place(place, r);
            }
            TStmt::Call(e) => {
                self.eval(e);
                if matches!(
                    e.kind,
                    TKind::Builtin(Builtin::Panic | Builtin::Uncaught, _)
                ) {
                    self.env.dead = true;
                }
            }
            TStmt::If(arms, els) => {
                let mut out: Option<Env> = None;
                let mut merge = |env: &Env| match &mut out {
                    Some(o) => o.join(env),
                    None => out = Some(env.clone()),
                };
                for (cond, body) in arms {
                    self.touched.clear();
                    let no = self.cond(cond);
                    self.block(body);
                    merge(&self.env);
                    self.env = no;
                }
                if let Some(els) = els {
                    self.block(els);
                }
                merge(&self.env);
                self.env = out.expect("almeno un ramo");
            }
            TStmt::While(cond, body) => {
                self.enter_loop(s);
                let out = self.cond(cond);
                self.block(body);
                self.leave_loop(out);
            }
            TStmt::For {
                var,
                start,
                end,
                body,
            } => {
                let from = self.eval(start);
                let to = self.eval(end);
                let before = self.fork();
                let entry = self.fork();
                self.enter_loop(s);
                let out = std::mem::replace(&mut self.env, before);
                // Se c'è almeno un giro, `end` passa `start`.
                self.refine(end, range(from.lo.saturating_add(1), i64::MAX));
                self.widen_moving(s);
                let turns = (i128::from(to.hi) - i128::from(from.lo)).max(0);
                let mut out = out;
                self.accumulate(body, turns, &entry, &mut out);
                let i = range(from.lo, to.hi.saturating_sub(1));
                if from.is_empty() || to.is_empty() || i.is_empty() {
                    self.env.dead = true;
                }
                self.set(*var, i);
                if self.all.record && !self.env.dead {
                    self.prove(*var, end, body);
                }
                self.block(body);
                self.leave_loop(out);
            }
            TStmt::ParFor(p) => {
                let from = self.eval(&p.start);
                let to = self.eval(&p.end);
                self.eval(&p.by);
                self.enter_loop(s);
                let out = self.fork();
                self.set(p.var, range(from.lo, to.hi.saturating_sub(1)));
                // La riga è un pezzo dell'array: ciò che si scrive in una si legge
                // nell'altro.
                self.set(p.row, self.var(p.array));
                self.set(p.array, self.var(p.row));
                self.block(&p.body);
                self.leave_loop(out);
            }
            TStmt::ForEach(each) => {
                if let Some(init) = &each.init {
                    let r = self.eval(init);
                    self.set(each.source, r);
                }
                let entry = self.fork();
                self.enter_loop(s);
                let mut out = self.fork();
                self.accumulate(&each.body, i128::from(LENGTH), &entry, &mut out);
                let r = if self.func.locals[each.source] == Type::Str {
                    range(0, 255)
                } else {
                    self.var(each.source)
                };
                self.set(each.var, r);
                if let Some(index) = each.index {
                    self.set(index, range(0, LENGTH - 1));
                }
                self.block(&each.body);
                self.leave_loop(out);
            }
            TStmt::Match(m) => {
                for (v, e) in &m.hoisted {
                    let r = self.eval(e);
                    self.set(*v, r);
                }
                let r = self.eval(&m.value);
                // I rami le dimenticano: servono a ognuno.
                let touched = self.touched.clone();
                self.set(m.var, r);
                let start = self.fork();
                let mut out = Env {
                    vars: Vec::new(),
                    dead: true,
                };
                for (n, arm) in m.arms.iter().enumerate() {
                    self.env = start.clone();
                    self.all.work += start.vars.len();
                    // L'ultimo ramo può valere anche per ciò che resta.
                    let keys = arm.keys.iter();
                    if let (Some(&lo), Some(&hi), true, true) = (
                        keys.clone().min(),
                        keys.max(),
                        n + 1 < m.arms.len(),
                        self.is_int(m.var),
                    ) {
                        self.touched.clone_from(&touched);
                        self.refine(&m.value, range(lo, hi));
                        if !self.env.dead {
                            self.env.vars[m.var] = r.meet(range(lo, hi));
                        }
                    }
                    self.block(&arm.body);
                    out.join(&self.env);
                }
                self.env = out;
            }
            TStmt::Break => {
                let env = self.fork();
                self.breaks.last_mut().expect("ciclo aperto").join(&env);
                self.env.dead = true;
            }
            TStmt::Continue => self.env.dead = true,
            TStmt::Return(e) => {
                if let Some(e) = e {
                    let r = self.eval(e);
                    if !self.env.dead {
                        self.all.returns(self.f, r);
                    }
                }
                self.env.dead = true;
            }
        }
    }

    /// Calcola una condizione: qui prosegue chi la trova vera, chi la trova falsa è
    /// il risultato.
    fn cond(&mut self, e: &'a TExpr) -> Env {
        match &e.kind {
            TKind::Bool(b) => {
                let mut other = self.fork();
                if *b {
                    other.dead = true;
                } else {
                    self.env.dead = true;
                }
                other
            }
            TKind::Not(x) => {
                let no = self.cond(x);
                std::mem::replace(&mut self.env, no)
            }
            TKind::Chain(first, rest) if first.ty == Some(Type::Scalar(Scalar::Bool)) => {
                let mut no = self.cond(first);
                for (op, _, x) in rest {
                    match op {
                        BinOp::And => {
                            let more = self.cond(x);
                            no.join(&more);
                        }
                        BinOp::Or => {
                            let mut yes = std::mem::replace(&mut self.env, no);
                            no = self.cond(x);
                            yes.join(&self.env);
                            self.env = yes;
                        }
                        // `==` fra due `bool`.
                        _ => {
                            self.env.join(&no);
                            self.eval(x);
                            no = self.fork();
                        }
                    }
                }
                no
            }
            TKind::Chain(first, rest) if int(first.ty) && rest.len() == 1 => {
                let (op, _, right) = &rest[0];
                let a = self.eval(first);
                let b = self.eval(right);
                let mut no = self.fork();
                let not = match op {
                    BinOp::Eq => BinOp::Ne,
                    BinOp::Ne => BinOp::Eq,
                    BinOp::Lt => BinOp::Ge,
                    BinOp::Ge => BinOp::Lt,
                    BinOp::Gt => BinOp::Le,
                    BinOp::Le => BinOp::Gt,
                    _ => return no,
                };
                self.compare(first, a, *op, right, b);
                std::mem::swap(&mut self.env, &mut no);
                self.compare(first, a, not, right, b);
                std::mem::swap(&mut self.env, &mut no);
                no
            }
            _ => {
                self.eval(e);
                self.fork()
            }
        }
    }

    /// Restringe con `left op right`, vera.
    fn compare(&mut self, left: &'a TExpr, a: Range, op: BinOp, right: &'a TExpr, b: Range) {
        if a.is_empty() || b.is_empty() {
            self.env.dead = true;
            return;
        }
        let (for_left, for_right) = match op {
            BinOp::Eq => (b, a),
            BinOp::Lt => {
                if a.lo == i64::MAX || b.hi == i64::MIN {
                    self.env.dead = true;
                    return;
                }
                (range(i64::MIN, b.hi - 1), range(a.lo + 1, i64::MAX))
            }
            BinOp::Le => (range(i64::MIN, b.hi), range(a.lo, i64::MAX)),
            BinOp::Gt => return self.compare(right, b, BinOp::Lt, left, a),
            BinOp::Ge => return self.compare(right, b, BinOp::Le, left, a),
            // `!=` con un estremo lo toglie.
            BinOp::Ne => (without(a, b), without(b, a)),
            _ => return,
        };
        self.refine(left, for_left);
        self.refine(right, for_right);
    }

    /// Il valore di `e` sta in `r`: che cosa dice delle sue variabili. Vale solo
    /// subito dopo averla calcolata senza trap: i conti fatti sono esatti.
    fn refine(&mut self, e: &'a TExpr, r: Range) {
        if r == FULL || self.env.dead {
            return;
        }
        match &e.kind {
            TKind::Var(v) if self.is_int(*v) && !self.touched.contains(v) => {
                let new = self.env.vars[*v].meet(r);
                self.env.vars[*v] = new;
                self.env.dead |= new.is_empty();
            }
            TKind::Chain(first, rest) if int(e.ty) => {
                if let [(BinOp::Mul, _, k)] = rest.as_slice() {
                    if let TKind::Int(k @ 1..) = k.kind {
                        let (lo, hi) = r.wide();
                        let k = i128::from(k);
                        self.refine(first, clip(-(-lo).div_euclid(k), hi.div_euclid(k)));
                    }
                    return;
                }
                if rest.len() > 8 || !rest.iter().all(|x| matches!(x.0, BinOp::Add | BinOp::Sub)) {
                    return;
                }
                let terms: Vec<(bool, &'a TExpr)> = std::iter::once((false, &**first))
                    .chain(rest.iter().map(|x| (x.0 == BinOp::Sub, &x.2)))
                    .collect();
                let each: Vec<Range> = terms.iter().map(|t| self.peek(t.1)).collect();
                if each.iter().any(|r| r.is_empty()) {
                    return;
                }
                for (n, &(minus, x)) in terms.iter().enumerate() {
                    // Ciò che resta togliendo gli altri.
                    let (mut lo, mut hi) = r.wide();
                    for (m, other) in each.iter().enumerate() {
                        if m != n {
                            let (l, h) = other.wide();
                            if terms[m].0 {
                                (lo, hi) = (lo + l, hi + h);
                            } else {
                                (lo, hi) = (lo - h, hi - l);
                            }
                        }
                    }
                    if minus {
                        (lo, hi) = (-hi, -lo);
                    }
                    self.refine(x, clip(lo, hi));
                }
            }
            _ => {}
        }
    }

    /// L'intervallo di un'espressione già calcolata, senza seguirne gli effetti.
    fn peek(&self, e: &TExpr) -> Range {
        self.look(e, &|v| {
            if self.touched.contains(&v) {
                self.all.cells[self.f][v]
            } else {
                self.var(v)
            }
        })
    }

    /// L'intervallo di `e` dati quelli delle variabili.
    fn look(&self, e: &TExpr, var: &dyn Fn(usize) -> Range) -> Range {
        match &e.kind {
            TKind::Int(k) => range(*k, *k),
            TKind::Var(v) if self.is_int(*v) => var(*v),
            TKind::Builtin(Builtin::Len, _) => LENGTHS,
            TKind::Place(p) if matches!(p.steps.last(), Some(s) if matches!(s.kind, StepKind::Byte(_))) => {
                range(0, 255)
            }
            TKind::Place(p) => p.var().map_or(FULL, var),
            TKind::Call(g, _) => self.all.rets[*g],
            TKind::Chain(first, rest) if int(e.ty) => {
                let mut acc = self.look(first, var);
                for (op, _, x) in rest {
                    acc = apply(*op, acc, self.look(x, var), None).0;
                }
                acc
            }
            _ => FULL,
        }
    }

    /// Calcola la radice e gli indici di un posto: ciò che la radice contiene e
    /// l'indice che si può fondere col limite.
    fn place_indices(&mut self, p: &'a Place) -> (Range, Option<*const TExpr>) {
        let content = match &p.root {
            Root::Temp(e) => self.eval(e),
            Root::Var(v) => self.var(*v),
        };
        let mut count = 0;
        let mut fused = None;
        for s in &p.steps {
            if let StepKind::Index(i) | StepKind::Byte(i) = &s.kind {
                count += 1;
                self.fusable = None;
                self.eval(i);
                fused = self.fusable.filter(|&x| std::ptr::eq(x, &**i));
            }
        }
        // Con due indici, il conto del secondo precede il limite del primo.
        (content, fused.filter(|_| count == 1))
    }

    fn fuse(&mut self, index: Option<*const TExpr>) {
        if self.all.record && !self.env.dead {
            self.all.known.fused.extend(index);
        }
    }

    /// I limiti del posto sono passati.
    fn passed(&mut self, p: &'a Place) {
        for s in &p.steps {
            if let StepKind::Index(i) | StepKind::Byte(i) = &s.kind {
                self.refine(i, range(0, LENGTH - 1));
            }
        }
    }

    /// Vero se calcolare `e` non può andare in trap né avere effetti. Va chiesto
    /// nel giro che registra, dopo averla calcolata.
    fn quiet(&self, e: &TExpr) -> bool {
        match &e.kind {
            TKind::Int(_) | TKind::Float(_) | TKind::Bool(_) | TKind::Var(_) => true,
            TKind::Builtin(Builtin::Len, args) => matches!(args[0].kind, TKind::Var(_)),
            TKind::Chain(first, rest) if int(e.ty) => {
                let known = &self.all.known.ops;
                let free = |n: usize| {
                    let at = known.get(&(e as *const TExpr, n));
                    at.is_some_and(|f| {
                        !matches!(
                            f,
                            Free::Divide { zero: true, .. } | Free::Divide { min: true, .. }
                        )
                    })
                };
                self.quiet(first)
                    && rest
                        .iter()
                        .enumerate()
                        .all(|(n, (_, _, x))| free(n) && self.quiet(x))
            }
            _ => false,
        }
    }

    /// Una catena di operazioni su `i64` che dà un `i64`.
    fn chain(&mut self, e: &'a TExpr, first: &'a TExpr, rest: &'a [(BinOp, u32, TExpr)]) -> Range {
        if self.all.record && !self.env.dead {
            if let Some(l) = super::range::of_variable(e) {
                self.all.known.vars.insert(e, self.env.vars[l.var()]);
            }
        }
        let mut acc = self.eval(first);
        let mut ranges = Vec::new();
        // I risultati esatti delle somme che restano da controllare.
        let mut open: Vec<Open> = Vec::new();
        for (n, (op, _, x)) in rest.iter().enumerate() {
            let b = self.eval(x);
            ranges.push(b);
            let literal = match x.kind {
                TKind::Int(k) => Some(k),
                _ => None,
            };
            let (r, free) = apply(*op, acc, b, literal);
            match free {
                Some(free) => self.free(e, n, free),
                None if matches!(op, BinOp::Add | BinOp::Sub) && !r.is_empty() => {
                    let (lo, hi) = exact(*op, acc, b);
                    open.push((n, lo, hi));
                }
                None => {}
            }
            acc = r;
        }
        self.fusable = None;
        if self.all.record && !self.env.dead && !acc.is_empty() {
            if let Some(&(from, ..)) = open.first() {
                let silent = rest[from + 1..].iter().all(|x| self.quiet(&x.2));
                if silent && far(rest, &ranges, &open) {
                    self.fusable = Some(e);
                }
            }
        }
        acc
    }

    /// Le prove del controllo raggruppato di `for v in ..end`, nel suo ordine.
    fn prove(&mut self, v: usize, end: &'a TExpr, body: &'a [TStmt]) {
        let Some((indices, chains)) = group::proofs(&self.all.p.funcs, self.func, v, body) else {
            return;
        };
        let before = self.fork();
        let from = self.env.vars[v].lo;
        let mut proofs = Vec::new();
        for &(_, e) in &indices {
            let known = self.entry(e);
            proofs.push(Proof {
                last: known.plain,
                rising: known.rising,
                ..Proof::default()
            });
            // Passato il limite: di `v` vale solo il massimo, che è all'ultimo giro.
            self.refine(e, range(0, LENGTH - 1));
            self.env.vars[v].lo = from;
            let most = self.env.vars[v].hi.saturating_add(1);
            self.refine(end, range(i64::MIN, most));
            if self.env.dead {
                // Non passa mai: il ciclo veloce non si esegue.
                self.env = before;
                return;
            }
        }
        for (&(array, e), mut proof) in indices.iter().zip(proofs) {
            proof.first = self.entry(e).plain;
            self.all.known.proofs.insert((array, e), proof);
        }
        for e in chains {
            if self.entry(e).exact {
                self.all.known.sums.insert(e);
            }
        }
        self.env = before;
    }

    /// Un conto affine calcolato con ciò che si sa qui, prima di ogni controllo del
    /// corpo.
    fn entry(&mut self, e: &TExpr) -> Entry {
        self.entry_range(e).1
    }

    /// Come `entry`, con l'intervallo del risultato. Ogni parte si visita una volta
    /// sola: due sarebbero un tempo esponenziale nella profondità.
    fn entry_range(&mut self, e: &TExpr) -> (Range, Entry) {
        self.all.work += 1;
        let TKind::Chain(first, rest) = &e.kind else {
            let r = self.peek(e);
            let leaf = Entry {
                exact: true,
                plain: true,
                rising: r.lo >= 0,
            };
            return (r, leaf);
        };
        let (mut acc, part) = self.entry_range(first);
        let (mut exact_parts, mut rising) = (part.exact, part.rising);
        let mut ranges = Vec::new();
        let mut open: Vec<Open> = Vec::new();
        for (n, (op, _, x)) in rest.iter().enumerate() {
            let (b, part) = self.entry_range(x);
            exact_parts &= part.exact;
            // Una differenza, anche dentro un addendo, può scendere mentre `v` sale.
            rising &= part.rising && matches!(op, BinOp::Add | BinOp::Mul);
            ranges.push(b);
            let (r, free) = apply(*op, acc, b, None);
            if r.is_empty() {
                // Trabocca sempre: niente da promettere.
                let nothing = Entry {
                    exact: false,
                    plain: false,
                    rising: false,
                };
                return (EMPTY, nothing);
            }
            if free.is_none() {
                let (lo, hi) = exact(*op, acc, b);
                open.push((n, lo, hi));
            }
            acc = r;
        }
        let known = Entry {
            exact: exact_parts && open.is_empty(),
            plain: exact_parts && far(rest, &ranges, &open),
            rising: exact_parts && rising,
        };
        (acc, known)
    }

    fn eval_all(&mut self, list: &'a [TExpr]) -> Range {
        list.iter().fold(EMPTY, |r, e| r.hull(self.eval(e)))
    }

    /// Calcola un'espressione: dà l'intervallo degli `i64` che il valore contiene.
    fn eval(&mut self, e: &'a TExpr) -> Range {
        self.all.work += 1;
        match &e.kind {
            TKind::Int(k) => range(*k, *k),
            TKind::Float(_) | TKind::Str(_) => EMPTY,
            TKind::Var(v) | TKind::Move(v) => self.var(*v),
            TKind::Payload { var, .. } => {
                // I posti che un caso non usa valgono zero.
                self.all.cells[self.f][*var].hull(range(0, 0))
            }
            TKind::Place(p) => {
                let (content, fused) = self.place_indices(p);
                self.fuse(fused);
                self.passed(p);
                match p.steps.last().map(|s| &s.kind) {
                    Some(StepKind::Byte(_)) => range(0, 255),
                    _ => content,
                }
            }
            TKind::Mut(p) => {
                // Il limite si controlla dopo gli altri argomenti.
                self.place_indices(p).0
            }
            TKind::Build(v) | TKind::Array(v) => self.eval_all(v),
            TKind::Variant(_, v) => self.eval_all(v).hull(range(0, 0)),
            TKind::Call(f, args) => self.user_call(*f, args),
            TKind::Extern(_) => FULL,
            TKind::Else(x, other) => {
                let r = self.eval(x);
                let env = self.fork();
                let r = r.hull(self.eval(other));
                self.env.join(&env);
                r
            }
            TKind::Try(x) => self.eval(x),
            TKind::IsNone(x) => {
                self.eval(x);
                EMPTY
            }
            TKind::Builtin(b, args) => self.builtin(*b, args, e),
            TKind::Neg(x) => {
                let r = self.eval(x);
                if !int(e.ty) || r.is_empty() {
                    return r;
                }
                if r.lo > i64::MIN {
                    self.free(e, 0, Free::Plain);
                }
                let (lo, hi) = r.wide();
                clip(-hi, -lo)
            }
            TKind::Bool(_) | TKind::Not(_) => {
                let no = self.cond(e);
                self.env.join(&no);
                EMPTY
            }
            TKind::Chain(first, rest) => {
                if int(e.ty) {
                    return self.chain(e, first, rest);
                }
                if e.ty == Some(Type::Scalar(Scalar::Bool))
                    && matches!(first.ty, Some(Type::Scalar(Scalar::Bool | Scalar::I64)))
                {
                    let no = self.cond_chain(e, first, rest);
                    self.env.join(&no);
                    return EMPTY;
                }
                self.eval(first);
                for (_, _, x) in rest {
                    self.eval(x);
                }
                EMPTY
            }
        }
    }

    /// `cond` di una catena, che non torna a `eval` con la stessa espressione.
    fn cond_chain(
        &mut self,
        e: &'a TExpr,
        first: &'a TExpr,
        rest: &'a [(BinOp, u32, TExpr)],
    ) -> Env {
        if first.ty == Some(Type::Scalar(Scalar::Bool)) || rest.len() == 1 {
            return self.cond(e);
        }
        self.eval(first);
        for (_, _, x) in rest {
            let before = self.fork();
            self.eval(x);
            self.env.join(&before);
        }
        self.fork()
    }

    fn user_call(&mut self, g: usize, args: &'a [TExpr]) -> Range {
        let mut given = Vec::with_capacity(args.len());
        for a in args {
            given.push(self.eval(a));
        }
        if self.env.dead {
            return EMPTY;
        }
        if self.all.next.is_none() {
            self.all.callers[g].insert(self.f);
            if !self.all.reached[g] {
                self.all.reached[g] = true;
                self.all.dirty[g] = true;
            }
        }
        for (i, r) in given.into_iter().enumerate() {
            self.all.write(g, i, r);
        }
        for (i, a) in args.iter().enumerate() {
            if let TKind::Mut(p) = &a.kind {
                let back = self.all.cells[g][i];
                if let Some(v) = p.var() {
                    self.touched.push(v);
                    self.set(v, back);
                }
            }
        }
        self.all.rets[g]
    }

    fn builtin(&mut self, b: Builtin, args: &'a [TExpr], e: &'a TExpr) -> Range {
        let r: Vec<Range> = args.iter().map(|a| self.eval(a)).collect();
        let whole = int(args.first().and_then(|a| a.ty));
        match b {
            Builtin::Print
            | Builtin::ToF64
            | Builtin::Slice
            | Builtin::ToStr
            | Builtin::ReadInput
            | Builtin::Split
            | Builtin::Sort
            | Builtin::Swap
            | Builtin::Fields
            | Builtin::Trim
            | Builtin::StartsWith
            | Builtin::EndsWith
            | Builtin::Chr
            | Builtin::Join
            | Builtin::AllIn
            | Builtin::Panic
            | Builtin::Uncaught
            | Builtin::Sqrt => EMPTY,
            Builtin::ParseF64 => range(0, 0),
            Builtin::ParseI64 | Builtin::ToI64 => FULL,
            Builtin::Array => r[1],
            Builtin::Copy | Builtin::Pop => r[0],
            Builtin::Len => LENGTHS,
            // Un `i64?`.
            Builtin::IndexOf => LENGTHS,
            Builtin::Push => {
                if let TKind::Mut(p) = &args[0].kind {
                    self.set_place(p, r[1]);
                }
                EMPTY
            }
            Builtin::Abs if whole => {
                if r[0].is_empty() {
                    return EMPTY;
                }
                if r[0].lo > i64::MIN {
                    self.free(e, 0, Free::Plain);
                }
                let (lo, hi) = r[0].wide();
                let least = if lo <= 0 && hi >= 0 {
                    0
                } else {
                    lo.abs().min(hi.abs())
                };
                clip(least, lo.abs().max(hi.abs()))
            }
            Builtin::Abs => EMPTY,
            Builtin::Min | Builtin::Max if !whole => EMPTY,
            _ if r.iter().any(|r| r.is_empty()) => EMPTY,
            Builtin::Min => range(r[0].lo.min(r[1].lo), r[0].hi.min(r[1].hi)),
            Builtin::Max => range(r[0].lo.max(r[1].lo), r[0].hi.max(r[1].hi)),
            Builtin::BitAnd => match (r[0].lo >= 0, r[1].lo >= 0) {
                (true, true) => range(0, r[0].hi.min(r[1].hi)),
                (true, false) => range(0, r[0].hi),
                (false, true) => range(0, r[1].hi),
                (false, false) => FULL,
            },
            Builtin::BitOr | Builtin::BitXor => {
                if r[0].lo >= 0 && r[1].lo >= 0 {
                    // Nessun bit sopra il più alto dei due.
                    let top = r[0].hi.max(r[1].hi) as u64;
                    range(
                        0,
                        (u64::MAX.checked_shr(top.leading_zeros()).unwrap_or(0)) as i64,
                    )
                } else {
                    FULL
                }
            }
            Builtin::BitNot => range(!r[0].hi, !r[0].lo),
            Builtin::Shl | Builtin::Shr => {
                let valid = range(0, 63);
                if r[1].inside(valid) {
                    self.free(e, 0, Free::Plain);
                }
                self.refine(&args[1], valid);
                let n = r[1].meet(valid);
                if n.is_empty() {
                    return EMPTY;
                }
                if b == Builtin::Shl {
                    let most = i128::from(r[0].hi) << n.hi;
                    if r[0].lo >= 0 && most <= i128::from(i64::MAX) {
                        range(0, most as i64)
                    } else {
                        FULL
                    }
                } else if r[0].lo >= 0 {
                    range(0, r[0].hi >> n.lo)
                } else if n.lo > 0 {
                    range(0, (u64::MAX >> n.lo) as i64)
                } else {
                    FULL
                }
            }
            Builtin::WrappingAdd | Builtin::WrappingMul => {
                let op = if b == Builtin::WrappingAdd {
                    BinOp::Add
                } else {
                    BinOp::Mul
                };
                let (lo, hi) = exact(op, r[0], r[1]);
                let fits = clip(lo, hi);
                if fits.wide() == (lo, hi) {
                    fits
                } else {
                    FULL
                }
            }
        }
    }
}

/// `a` senza l'unico valore di `b`, se è un estremo.
fn without(a: Range, b: Range) -> Range {
    if b.lo != b.hi {
        return a;
    }
    let lo = if a.lo == b.lo {
        a.lo.saturating_add(1)
    } else {
        a.lo
    };
    let hi = if a.hi == b.lo {
        a.hi.saturating_sub(1)
    } else {
        a.hi
    };
    range(lo, hi)
}
