//! Le regole di memoria che seguono il flusso, sull'albero tipizzato:
//! E0506 (chi cambia sta da solo nell'istruzione), E0513 (ciò che è in prestito
//! non cambia) ed E0514 (ciò che è ceduto non si usa).
//!
//! Da queste segue che durante il calcolo di un'istruzione niente di ciò che ha
//! letto può cambiare o sparire: per questo il codice generato legge sempre in
//! prestito.

use std::collections::{BTreeMap, HashMap, HashSet};

use crate::diag::{Diag, LineMap, Span};
use crate::tast::*;

pub(super) fn check(
    lines: &LineMap,
    f: &TFunc,
    names: &[&str],
    sources: &[Option<usize>],
    errs: &mut Vec<Diag>,
) {
    let mut m = Memory {
        src: lines.source(),
        lines,
        names,
        sources,
        roots: roots(sources),
        errs,
        loops: Vec::new(),
        cessions: 0,
    };
    // E0513 per primo: un `mut` nell'ultima istruzione di un prestito è anche un
    // E0506, ma la regola violata è quella del prestito.
    m.borrows(&f.body, &mut Vec::new());
    m.alone(&f.body);
    m.flow(&f.body, &mut Moved::new());
}

/// Gli usi di un'intestazione, passati uno per uno a chi li chiede.
type Uses<'u> = dyn Fn(&mut dyn FnMut(usize, Access, Span)) + 'u;

/// Le variabili cedute su almeno un percorso che arriva fin qui.
type Moved = BTreeMap<usize, Cession>;

#[derive(Clone, Copy)]
struct Cession {
    at: Span,
    /// Il numero d'ordine della cessione nell'analisi.
    order: u32,
}

struct Loop {
    /// Le cessioni con un numero più alto sono fatte da un giro di questo ciclo.
    since: u32,
    /// Le variabili dichiarate nel corpo: a ogni giro sono nuove.
    declared: HashSet<usize>,
    /// Ciò che è ceduto a uno dei `break`.
    breaks: Moved,
    /// Le variabili già segnalate, anche con più `continue`.
    reported: HashSet<usize>,
}

/// Una radice che non può cambiare.
struct Lock {
    root: usize,
    /// Il prestito che la trattiene; per un `for ... in`, la sua `x`.
    holder: usize,
    /// Il posto da cui viene.
    place: Option<Span>,
    /// Vero per un `let`, falso per un `for ... in`.
    borrow: bool,
    /// Il nome viene da un ramo di `match`.
    arm: bool,
    /// Vero nell'ultima istruzione di un prestito, se è un'assegnazione: la
    /// scrittura della destinazione avviene dopo aver letto.
    assigning: bool,
}

struct Memory<'a> {
    src: &'a str,
    lines: &'a LineMap,
    names: &'a [&'a str],
    /// Vedi `roots`.
    roots: Vec<usize>,
    errs: &'a mut Vec<Diag>,
    sources: &'a [Option<usize>],
    loops: Vec<Loop>,
    /// Quante cessioni si sono viste finora.
    cessions: u32,
}

/// Di ogni variabile, quella da cui in ultima analisi è preso il prestito. Si
/// calcola una volta: risalire ogni volta una catena di prestiti di prestiti
/// costerebbe un tempo cubico nella sua lunghezza.
fn roots(sources: &[Option<usize>]) -> Vec<usize> {
    let mut roots: Vec<usize> = (0..sources.len()).collect();
    for var in 0..sources.len() {
        let mut at = var;
        // Di solito l'origine è dichiarata prima, e la sua radice è già nota.
        while let Some(source) = sources[at].filter(|&s| s != at) {
            at = source;
            if at < var {
                at = roots[at];
                break;
            }
        }
        roots[var] = at;
    }
    roots
}

/// Le variabili nominate da un'istruzione, blocchi annidati compresi.
fn mentions(s: &TStmt, found: &mut dyn FnMut(usize)) {
    s.accesses(&mut |v, _, _| found(v));
    s.each_block(&mut |b| b.iter().for_each(|s| mentions(s, found)));
}

/// Un prestito di un blocco.
struct BorrowEnd {
    /// L'istruzione che lo dichiara.
    declared: usize,
    var: usize,
    place: Span,
    arm: bool,
    /// L'ultima istruzione del blocco che lo nomina, o che nomina un prestito
    /// derivato.
    end: usize,
}

/// Dove finisce un prestito (regola 4).
fn borrow_ends(block: &[TStmt], sources: &[Option<usize>]) -> Vec<BorrowEnd> {
    let borrows: Vec<(usize, usize, Span, bool)> = block
        .iter()
        .enumerate()
        .filter_map(|(k, s)| match s {
            TStmt::Borrow(v, e) => {
                let arm = matches!(e.kind, TKind::Payload { .. });
                Some((k, *v, e.span(), arm))
            }
            _ => None,
        })
        .collect();
    if borrows.is_empty() {
        return Vec::new();
    }
    let mut last: HashMap<usize, usize> = HashMap::new();
    for (k, s) in block.iter().enumerate() {
        mentions(s, &mut |v| {
            last.insert(v, k);
        });
    }
    // Un derivato è dichiarato dopo la sua origine: all'indietro, la fine di
    // ciascuno passa a quella da cui viene.
    let mut ends = Vec::with_capacity(borrows.len());
    let mut derived: HashMap<usize, usize> = HashMap::new();
    for &(k, v, place, arm) in borrows.iter().rev() {
        let end = k
            .max(last.get(&v).copied().unwrap_or(k))
            .max(derived.get(&v).copied().unwrap_or(k));
        if let Some(source) = sources[v] {
            let e = derived.entry(source).or_insert(end);
            *e = (*e).max(end);
        }
        ends.push(BorrowEnd {
            declared: k,
            var: v,
            place,
            arm,
            end,
        });
    }
    ends
}

impl Memory<'_> {
    fn error(&mut self, code: &'static str, span: Span, msg: String, help: String) {
        self.errs.push(Diag::new(code, span, msg).help(help));
    }

    fn text(&self, span: Span) -> &str {
        self.src
            .get(span.start as usize..span.end as usize)
            .unwrap_or("x")
    }

    /// E0506, istruzione per istruzione.
    fn alone(&mut self, block: &[TStmt]) {
        for s in block {
            match s {
                // Ogni condizione di una catena `else if` conta a sé.
                TStmt::If(arms, _) => {
                    for (cond, _) in arms {
                        let mut uses = Vec::new();
                        counted(cond, &mut Vec::new(), &mut |v, a, span| {
                            uses.push((v, a, span))
                        });
                        self.alone_in(&uses);
                    }
                }
                _ => {
                    let mut uses = Vec::new();
                    s.own_accesses(&mut |v, a, span| uses.push((v, a, span)));
                    s.each_expr(&mut |e| {
                        counted(e, &mut Vec::new(), &mut |v, a, span| {
                            uses.push((v, a, span))
                        })
                    });
                    // La divisione di un `par for` conta come `mut` per i prestiti;
                    // nell'intestazione l'array si può ancora leggere, come `len(a)`.
                    if let TStmt::ParFor(par) = s {
                        for u in uses.iter_mut().filter(|u| u.0 == par.array) {
                            if u.2 == par.span && u.1 == Access::Mut {
                                u.1 = Access::Read;
                            }
                        }
                    }
                    self.alone_in(&uses);
                }
            }
            s.each_block(&mut |b| self.alone(b));
        }
    }

    fn alone_in(&mut self, uses: &[(usize, Access, Span)]) {
        let mut count: HashMap<usize, u32> = HashMap::new();
        for &(v, _, _) in uses {
            *count.entry(v).or_insert(0) += 1;
        }
        let mut reported = HashSet::new();
        for &(v, access, span) in uses {
            let changes = matches!(access, Access::Mut | Access::Move);
            if !changes || count[&v] < 2 || !reported.insert(v) {
                continue;
            }
            let n = self.names[v];
            let (what, help) = if access == Access::Move {
                (
                    "is moved",
                    format!("first write `let w = copy({n})` and use `w` in the other place"),
                )
            } else {
                (
                    "is passed with `mut`",
                    format!("first compute with `let` the value that uses `{n}`, then write this statement"),
                )
            };
            self.error(
                "E0506",
                span,
                format!("`{n}` {what} and appears elsewhere in the same statement"),
                help,
            );
        }
    }

    /// E0513: ciò che è in prestito non si scrive, non si cede e non si passa
    /// con `mut`.
    fn borrows(&mut self, block: &[TStmt], locks: &mut Vec<Lock>) {
        let ends = borrow_ends(block, self.sources);
        for (k, s) in block.iter().enumerate() {
            let mark = locks.len();
            let assignment = matches!(s, TStmt::Assign { .. } | TStmt::Store { .. });
            for b in &ends {
                if b.declared < k && k <= b.end {
                    locks.push(Lock {
                        root: self.roots[b.var],
                        holder: b.var,
                        place: Some(b.place),
                        borrow: true,
                        arm: b.arm,
                        assigning: assignment && k == b.end,
                    });
                }
            }
            if !locks.is_empty() {
                self.locked(s, locks);
            }
            if let TStmt::ForEach(each) = s {
                let lent = each.init.as_ref().and_then(|e| match &e.kind {
                    TKind::Place(p) if !each.owns => p.var().map(|v| (v, Some(e.span()))),
                    _ => None,
                });
                let (var, place) = lent.unwrap_or((each.source, None));
                locks.push(Lock {
                    root: self.roots[var],
                    holder: each.var,
                    place,
                    borrow: false,
                    arm: false,
                    assigning: false,
                });
            }
            s.each_block(&mut |b| self.borrows(b, locks));
            locks.truncate(mark);
        }
    }

    fn locked(&mut self, s: &TStmt, locks: &[Lock]) {
        let mut changes = Vec::new();
        s.accesses(&mut |v, a, span| {
            if a != Access::Read {
                changes.push((v, a, span));
            }
        });
        for (v, access, span) in changes {
            let target = self.roots[v];
            let Some(lock) = locks
                .iter()
                .find(|l| l.root == target && !(l.assigning && access == Access::Write))
            else {
                continue;
            };
            let (n, holder) = (self.names[target], self.names[lock.holder]);
            let (msg, help) = if lock.borrow {
                let place = lock.place.map_or(n, |p| self.text(p));
                (
                    format!("`{n}` is borrowed by `{holder}`, which is still needed: it cannot be changed or moved"),
                    if lock.arm {
                        format!("examine a copy: `let t = copy({place})` and then `match t`")
                    } else {
                        format!("take a copy: `let {holder} = copy({place})`")
                    },
                )
            } else {
                let what = lock.place.map_or(n, |p| self.text(p));
                (
                    format!(
                        "`{n}` is being looped over by a `for ... in`: the body cannot change it"
                    ),
                    format!("loop over a copy: `for {holder} in copy({what})`"),
                )
            };
            self.error("E0513", span, msg, help);
            return;
        }
    }

    /// E0514: dopo aver ceduto un nome non lo si usa finché non lo si riassegna.
    /// Ritorna `false` se il controllo non arriva in fondo.
    fn flow(&mut self, block: &[TStmt], moved: &mut Moved) -> bool {
        for s in block {
            match s {
                TStmt::If(arms, els) => {
                    let mut out: Option<Moved> = None;
                    for (cond, body) in arms {
                        self.header(&|f| cond.accesses(f), moved);
                        let mut inside = moved.clone();
                        if self.flow(body, &mut inside) {
                            join(out.get_or_insert_with(Moved::new), inside);
                        }
                    }
                    let mut other = moved.clone();
                    if els.as_ref().is_none_or(|b| self.flow(b, &mut other)) {
                        join(out.get_or_insert_with(Moved::new), other);
                    }
                    let Some(out) = out else {
                        return false;
                    };
                    *moved = out;
                }
                TStmt::While(cond, body) => {
                    // La condizione fa parte del giro successivo.
                    let since = self.cessions;
                    self.header(&|f| cond.accesses(f), moved);
                    self.body(body, since, moved);
                }
                TStmt::For { body, .. } => {
                    self.header(&|f| s.accesses(f), moved);
                    self.body(body, self.cessions, moved);
                }
                TStmt::ForEach(each) => {
                    self.header(&|f| s.accesses(f), moved);
                    self.body(&each.body, self.cessions, moved);
                }
                TStmt::ParFor(par) => {
                    self.header(&|f| s.accesses(f), moved);
                    self.body(&par.body, self.cessions, moved);
                }
                TStmt::Break => {
                    if let Some(l) = self.loops.last_mut() {
                        join(&mut l.breaks, moved.clone());
                    }
                    return false;
                }
                TStmt::Continue => {
                    self.next_turn(moved);
                    return false;
                }
                TStmt::Return(_) => {
                    self.header(&|f| s.accesses(f), moved);
                    return false;
                }
                TStmt::Let(v, _) | TStmt::Borrow(v, _) => {
                    self.header(&|f| s.accesses(f), moved);
                    moved.remove(v);
                }
                TStmt::Assign { var, .. } => {
                    // La destinazione si scrive dopo aver calcolato il valore.
                    self.header(&|f| s.each_expr(&mut |e| e.accesses(f)), moved);
                    moved.remove(var);
                }
                TStmt::Store { .. } | TStmt::Call(_) => self.header(&|f| s.accesses(f), moved),
                // I rami coprono ogni valore: si arriva dopo solo da uno di loro.
                TStmt::Match(m) => {
                    // Le destinazioni si scrivono dopo aver calcolato i valori.
                    self.header(&|f| s.each_expr(&mut |e| e.accesses(f)), moved);
                    if let Some(r) = m.result {
                        moved.remove(&r);
                    }
                    let mut out: Option<Moved> = None;
                    for arm in &m.arms {
                        let mut inside = moved.clone();
                        if self.flow(&arm.body, &mut inside) {
                            join(out.get_or_insert_with(Moved::new), inside);
                        }
                    }
                    let Some(out) = out else {
                        return false;
                    };
                    *moved = out;
                }
            }
        }
        true
    }

    /// Gli usi di un'intestazione: niente di ceduto, poi le nuove cessioni.
    fn header(&mut self, uses: &Uses<'_>, moved: &mut Moved) {
        let mut all = Vec::new();
        uses(&mut |v, a, span| all.push((v, a, span)));
        for &(v, _, span) in &all {
            let Some(&Cession { at, .. }) = moved.get(&v) else {
                continue;
            };
            let n = self.names[v];
            let line = self.lines.line_of(at.start, span.start);
            self.error(
                "E0514",
                span,
                format!("`{n}` was moved at {line}: it cannot be used until you assign it again"),
                format!("at {line} write `copy({n})` instead of `{n}`"),
            );
            // Una sola segnalazione per cessione.
            moved.remove(&v);
        }
        for (v, access, span) in all {
            if access == Access::Move {
                self.cessions += 1;
                let order = self.cessions;
                moved.insert(v, Cession { at: span, order });
            }
        }
    }

    /// Il corpo di un ciclo. `moved` è lo stato prima del primo giro, e ne esce
    /// come dopo il ciclo: quello stato (zero giri) unito a quello di ogni
    /// `break`. `return` non porta dopo il ciclo.
    fn body(&mut self, body: &[TStmt], since: u32, moved: &mut Moved) {
        let mut declared = HashSet::new();
        declarations(body, &mut declared);
        self.loops.push(Loop {
            since,
            declared,
            breaks: Moved::new(),
            reported: HashSet::new(),
        });
        let mut inside = moved.clone();
        if self.flow(body, &mut inside) {
            self.next_turn(&inside);
        }
        if let Some(l) = self.loops.pop() {
            join(moved, l.breaks);
        }
    }

    /// In fondo al corpo e a `continue`, i percorsi che portano a un altro giro:
    /// ogni variabile esterna ceduta dal giro dev'essere di nuovo piena.
    fn next_turn(&mut self, moved: &Moved) {
        let Some(l) = self.loops.last_mut() else {
            return;
        };
        let lost: Vec<(usize, Span)> = moved
            .iter()
            .filter(|(v, c)| c.order > l.since && !l.declared.contains(v) && l.reported.insert(**v))
            .map(|(&v, c)| (v, c.at))
            .collect();
        for (v, at) in lost {
            let n = self.names[v];
            self.error(
                "E0514",
                at,
                format!(
                    "`{n}` is moved in a loop and not assigned again before the next iteration"
                ),
                format!("write `copy({n})`"),
            );
        }
    }
}

/// Gli usi che contano per la regola 5, cioè tutti tranne le letture ammesse
/// dalle 5b e 5c: in una chiamata che riceve `mut` un posto di radice `a`, `a`
/// si può leggere negli indici di quel posto, negli argomenti scalari e in
/// quelli calcolati. Indici e argomenti si calcolano prima dell'indirizzo del
/// posto; solo un nome o un posto è un prestito, ogni altra espressione dà un
/// valore suo, che non dipende più da `a`. `exempt`: le radici di cui qui non
/// si contano le letture.
fn counted(e: &TExpr, exempt: &mut Vec<usize>, f: &mut dyn FnMut(usize, Access, Span)) {
    // `push`, `pop`, `sort` e `swap` ricevono il posto come le funzioni.
    if let TKind::Call(_, args) | TKind::Builtin(_, args) = &e.kind {
        let roots: Vec<usize> = args
            .iter()
            .filter_map(|a| match &a.kind {
                TKind::Mut(p) => p.var(),
                _ => None,
            })
            .collect();
        for a in args {
            let mark = exempt.len();
            if let TKind::Mut(p) = &a.kind {
                if let Some(v) = p.var() {
                    f(v, Access::Mut, p.span());
                    exempt.push(v);
                }
                p.each_child(&mut |c| counted(c, exempt, f));
            } else {
                let computed = !matches!(a.kind, TKind::Var(_) | TKind::Place(_));
                if computed || matches!(a.ty, Some(Type::Scalar(_))) {
                    exempt.extend(&roots);
                }
                counted(a, exempt, f);
            }
            exempt.truncate(mark);
        }
        return;
    }
    if let Some((v, access, span)) = e.own_access() {
        if access != Access::Read || !exempt.contains(&v) {
            f(v, access, span);
        }
    }
    e.each_child(&mut |c| counted(c, exempt, f));
}

/// Di due percorsi resta la cessione più recente: se una viene dal giro in corso,
/// è quella che conta.
fn join(into: &mut Moved, from: Moved) {
    for (v, c) in from {
        let kept = into.entry(v).or_insert(c);
        if c.order > kept.order {
            *kept = c;
        }
    }
}

fn declarations(block: &[TStmt], found: &mut HashSet<usize>) {
    for s in block {
        match s {
            TStmt::Let(v, _) | TStmt::Borrow(v, _) => {
                found.insert(*v);
            }
            TStmt::For { var, .. } => {
                found.insert(*var);
            }
            TStmt::ForEach(each) => {
                found.extend([each.var, each.source]);
                found.extend(each.index);
            }
            TStmt::ParFor(par) => {
                found.extend([par.var, par.row]);
            }
            TStmt::Match(m) => {
                found.insert(m.var);
                found.extend(m.result);
            }
            _ => {}
        }
        s.each_block(&mut |b| declarations(b, found));
    }
}
