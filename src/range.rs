//! Ciò che si sa degli interi a tempo di compilazione, per togliere controlli:
//! espressioni lineari, intervalli dei parametri, contatori e indici certi.

use std::collections::HashMap;

use super::*;

const MIN: i128 = i64::MIN as i128;
const MAX: i128 = i64::MAX as i128;

/// `a * var + b`: per `var` in `lo..=hi` nessun passaggio del calcolo va in overflow.
#[derive(Clone, Copy)]
pub(super) struct Linear {
    var: Option<usize>,
    a: i128,
    b: i128,
    lo: i128,
    hi: i128,
}

impl Linear {
    fn new(var: Option<usize>, a: i128, b: i128) -> Linear {
        Linear {
            var,
            a,
            b,
            lo: MIN,
            hi: MAX,
        }
    }

    /// Restringe l'intervallo a dove anche questo valore sta in un `i64`.
    fn clamp(mut self) -> Option<Linear> {
        // Coefficienti enormi non servono: si rinuncia, così i conti restano piccoli.
        if self.a.abs() > 1 << 40 || self.b.abs() > 1 << 62 {
            return None;
        }
        // MIN <= a * v + b <= MAX
        match self.a.signum() {
            0 => {}
            1 => {
                self.lo = self.lo.max(-((self.b - MIN).div_euclid(self.a)));
                self.hi = self.hi.min((MAX - self.b).div_euclid(self.a));
            }
            _ => {
                let a = -self.a;
                self.lo = self.lo.max(-((MAX - self.b).div_euclid(a)));
                self.hi = self.hi.min((self.b - MIN).div_euclid(a));
            }
        }
        (self.lo <= self.hi).then_some(self)
    }

    /// La variabile da cui dipende. Le espressioni costanti non interessano.
    pub(super) fn var(&self) -> usize {
        self.var.expect("espressione con una variabile")
    }

    /// Il valore, senza controlli: esatto quando la variabile sta nell'intervallo.
    pub(super) fn emit(&self, g: &mut Gen) -> Value {
        let v = g.use_var(self.var())[0];
        let scaled = match self.a as i64 {
            1 => v,
            3 => {
                let double = g.b.ins().ishl_imm_u(v, 1);
                g.b.ins().iadd(double, v)
            }
            a => g.b.ins().imul_imm_s(v, a),
        };
        if self.b == 0 {
            scaled
        } else {
            g.b.ins().iadd_imm_s(scaled, self.b as i64)
        }
    }

    /// Vero a tempo di esecuzione se la variabile è fuori dall'intervallo;
    /// `None` se non può esserlo.
    pub(super) fn outside(&self, g: &mut Gen) -> Option<Value> {
        let v = g.use_var(self.var())[0];
        let (lo, hi) = (self.lo as i64, self.hi as i64);
        match (self.lo > MIN, self.hi < MAX) {
            (false, false) => None,
            (true, false) => Some(g.b.ins().icmp_imm_s(IntCC::SignedLessThan, v, lo)),
            (false, true) => Some(g.b.ins().icmp_imm_s(IntCC::SignedGreaterThan, v, hi)),
            (true, true) => {
                // `lo <= v <= hi` in un solo confronto senza segno.
                let from = g.b.ins().iadd_imm_s(v, lo.wrapping_neg());
                let span = g.int((self.hi - self.lo) as u64 as i64);
                Some(g.b.ins().icmp(IntCC::UnsignedGreaterThan, from, span))
            }
        }
    }
}

impl Linear {
    /// Un confronto solo, senza somme, al posto dei due di `outside`: falso se la
    /// variabile è fra zero e il massimo. Vero non vuol dire ancora fuori: può
    /// essere un numero negativo ammesso.
    pub(super) fn beyond(&self, g: &mut Gen) -> Option<Value> {
        if self.lo <= MIN || self.lo > 0 || self.hi < 0 || self.hi >= MAX {
            return None;
        }
        let v = g.use_var(self.var())[0];
        let hi = self.hi as i64;
        Some(g.b.ins().icmp_imm_u(IntCC::UnsignedGreaterThan, v, hi))
    }
}

/// `e` come funzione lineare di al più una variabile `i64`. L'intervallo è
/// l'intersezione di quelli di ogni risultato intermedio, come scritto nel
/// sorgente: `n * 3 - n * 2` va in overflow già in `n * 3`.
fn linear(e: &TExpr) -> Option<Linear> {
    if e.ty != Some(Type::Scalar(Scalar::I64)) {
        return None;
    }
    match &e.kind {
        TKind::Int(v) => Linear::new(None, 0, i128::from(*v)).clamp(),
        TKind::Var(v) => Some(Linear::new(Some(*v), 1, 0)),
        TKind::Chain(first, rest) => {
            let mut x = linear(first)?;
            for (op, _, y) in rest {
                let y = linear(y)?;
                if x.var.is_some() && y.var.is_some() && x.var != y.var {
                    return None;
                }
                let (a, b) = match op {
                    BinOp::Add => (x.a + y.a, x.b + y.b),
                    BinOp::Sub => (x.a - y.a, x.b - y.b),
                    BinOp::Mul if y.var.is_none() => (x.a.checked_mul(y.b)?, x.b.checked_mul(y.b)?),
                    BinOp::Mul if x.var.is_none() => (y.a.checked_mul(x.b)?, y.b.checked_mul(x.b)?),
                    _ => return None,
                };
                x = Linear {
                    var: x.var.or(y.var),
                    a,
                    b,
                    lo: x.lo.max(y.lo),
                    hi: x.hi.min(y.hi),
                }
                .clamp()?;
            }
            Some(x)
        }
        _ => None,
    }
}

/// Come `linear`, solo se dipende da una variabile.
pub(super) fn of_variable(e: &TExpr) -> Option<Linear> {
    linear(e).filter(|l| l.var.is_some())
}

/// Intervalli noti dei parametri `i64` senza `mut`, che sono immutabili. Ogni blocco annulla
/// alla fine ciò che ha imparato.
#[derive(Default)]
pub(super) struct Facts {
    known: HashMap<usize, (i64, i64)>,
    /// (parametro, valore di prima), per tornare indietro.
    log: Vec<(usize, Option<(i64, i64)>)>,
}

impl Facts {
    pub(super) fn mark(&self) -> usize {
        self.log.len()
    }

    pub(super) fn undo(&mut self, mark: usize) {
        while self.log.len() > mark {
            let Some((var, old)) = self.log.pop() else {
                break;
            };
            match old {
                Some(range) => self.known.insert(var, range),
                None => self.known.remove(&var),
            };
        }
    }
}

impl Gen<'_, '_> {
    /// Impara da `p < letterale` e simili, vera o falsa, se `p` è un parametro.
    pub(super) fn learn(&mut self, cond: &TExpr, truth: bool) {
        let TKind::Chain(first, rest) = &cond.kind else {
            return;
        };
        let (TKind::Var(v), [(op, _, right)]) = (&first.kind, rest.as_slice()) else {
            return;
        };
        let (v, TKind::Int(k)) = (*v, &right.kind) else {
            return;
        };
        let k = *k;
        // Un parametro `mut` cambia: di lui non si ricorda niente.
        if !self.shared.opt
            || v >= self.f.params
            || self.f.muts[v]
            || self.f.owns[v]
            || self.f.locals[v] != Type::Scalar(Scalar::I64)
        {
            return;
        }
        let old = self.facts.known.get(&v).copied();
        let (lo, hi) = old.unwrap_or((i64::MIN, i64::MAX));
        let new = match (op, truth) {
            (BinOp::Lt, true) | (BinOp::Ge, false) => (lo, hi.min(k.saturating_sub(1))),
            (BinOp::Ge, true) | (BinOp::Lt, false) => (lo.max(k), hi),
            (BinOp::Le, true) | (BinOp::Gt, false) => (lo, hi.min(k)),
            (BinOp::Gt, true) | (BinOp::Le, false) => (lo.max(k.saturating_add(1)), hi),
            (BinOp::Eq, true) | (BinOp::Ne, false) => (k, k),
            _ => return,
        };
        self.facts.log.push((v, old));
        self.facts.known.insert(v, new);
    }

    /// Espressione lineare in un parametro il cui intervallo noto esclude l'overflow.
    pub(super) fn safe_linear(&self, e: &TExpr) -> Option<Linear> {
        if self.facts.known.is_empty() {
            return None;
        }
        let l = of_variable(e)?;
        let &(lo, hi) = self.facts.known.get(&l.var())?;
        (l.lo <= i128::from(lo) && i128::from(hi) <= l.hi).then_some(l)
    }

    /// `v + k` o `v - k` con `v` contatore: la variabile e il passo.
    pub(super) fn counter_step(&self, e: &TExpr) -> Option<(usize, i64)> {
        let TKind::Chain(first, rest) = &e.kind else {
            return None;
        };
        let TKind::Var(v) = first.kind else {
            return None;
        };
        if !self.counters.get(v).copied().unwrap_or(false) {
            return None;
        }
        step(first, rest).map(|k| (v, k))
    }
}

/// `x + k` o `x - k` su `i64`, con `k` letterale fra 0 e 16: il passo con segno.
fn step(first: &TExpr, rest: &[(BinOp, u32, TExpr)]) -> Option<i64> {
    if first.ty != Some(Type::Scalar(Scalar::I64)) {
        return None;
    }
    let [(op, _, right)] = rest else {
        return None;
    };
    let TKind::Int(k) = right.kind else {
        return None;
    };
    match op {
        BinOp::Add if (0..=16).contains(&k) => Some(k),
        BinOp::Sub if (0..=16).contains(&k) => Some(-k),
        _ => None,
    }
}

/// Le variabili che partono da un letterale piccolo e cambiano solo con un altro
/// letterale piccolo o con `v = v ± k`: per andare in overflow servirebbero
/// almeno 2^57 assegnazioni.
pub(super) fn counters(f: &TFunc) -> Vec<bool> {
    let mut declared = vec![false; f.locals.len()];
    let mut free = vec![false; f.locals.len()];
    walk(&f.body, &mut declared, &mut free);
    declared.iter().zip(free).map(|(d, f)| *d && !f).collect()
}

fn small(e: &TExpr) -> bool {
    matches!(e.kind, TKind::Int(k) if k.unsigned_abs() <= 1 << 61)
}

/// `declared`: ha un `var` con un letterale; `free`: riceve un valore qualsiasi.
fn walk(block: &[TStmt], declared: &mut [bool], free: &mut [bool]) {
    for s in block {
        // Ciò che si passa con `mut` può cambiare in qualsiasi modo.
        s.accesses(&mut |v, access, _| {
            if access == Access::Mut {
                free[v] = true;
            }
        });
        match s {
            TStmt::Let(v, e) if small(e) => declared[*v] = true,
            TStmt::Let(v, _) | TStmt::Borrow(v, _) => free[*v] = true,
            TStmt::Assign { var, value, .. } => {
                let stepped = matches!(&value.kind, TKind::Chain(f, r)
                    if matches!(f.kind, TKind::Var(x) if x == *var) && step(f, r).is_some());
                if !small(value) && !stepped {
                    free[*var] = true;
                }
            }
            // Una scrittura in un campo di una variabile.
            TStmt::Store { place, .. } if !place.has_index() => {
                if let Some(v) = place.var() {
                    free[v] = true;
                }
            }
            _ => {}
        }
        s.each_block(&mut |b| walk(b, declared, free));
    }
}

/// `for i in k..len(a)` con `k` letterale non negativo e `a` che nel corpo non
/// cambia lunghezza: `(a, i)`, per cui `a[i]` è sempre nei limiti.
pub(super) fn whole(
    i: usize,
    start: &TExpr,
    end: &TExpr,
    body: &[TStmt],
) -> Option<(usize, usize)> {
    let (TKind::Int(k), TKind::Builtin(Builtin::Len, args)) = (&start.kind, &end.kind) else {
        return None;
    };
    let (TKind::Var(a), Some(Type::Array(_))) = (&args[0].kind, args[0].ty) else {
        return None;
    };
    (*k >= 0 && !resizes(body, *a)).then_some((*a, i))
}

/// Vero se il blocco può riassegnare `a` o cambiarne la lunghezza. Si guarda in
/// qualsiasi punto, condizioni, indici, valori e argomenti compresi: toglie la
/// certezza ogni cessione di `a`, e ogni posto di radice `a` passato con `mut`.
fn resizes(block: &[TStmt], a: usize) -> bool {
    block.iter().any(|s| {
        let mut changed = false;
        s.accesses(&mut |v, access, _| {
            // Scrivere un elemento o un campo di un elemento non cambia `len(a)`.
            let element = matches!(s, TStmt::Store { place, .. } if place.has_index());
            changed |= v == a
                && match access {
                    Access::Mut | Access::Move => true,
                    Access::Write => !element,
                    Access::Read => false,
                };
        });
        s.each_block(&mut |b| changed |= resizes(b, a));
        changed
    })
}
