//! `if c { v = e1 } else { v = e2 }` senza salti, e il resto per potenze di due.
//!
//! I due valori si calcolano entrambi e si sceglie con `select`: sono ammesse
//! solo espressioni senza effetti e senza trap. Di quelle lineari si controlla
//! prima l'intervallo; fuori, si esegue il codice normale in un blocco freddo.

use super::*;

/// `x % 2^k == 0` o `!= 0`: `(x, 2^k - 1, è un !=)`.
pub(super) fn power_test(e: &TExpr) -> Option<(&TExpr, i64, bool)> {
    let TKind::Chain(first, rest) = &e.kind else {
        return None;
    };
    let [(op @ (BinOp::Eq | BinOp::Ne), _, zero)] = rest.as_slice() else {
        return None;
    };
    let (TKind::Int(0), TKind::Chain(x, remainder)) = (&zero.kind, &first.kind) else {
        return None;
    };
    let [(BinOp::Rem, _, d)] = remainder.as_slice() else {
        return None;
    };
    let TKind::Int(d) = d.kind else {
        return None;
    };
    (d > 0 && d & (d - 1) == 0).then_some((&**x, d - 1, *op == BinOp::Ne))
}

/// `n / d` su `i64` con `d` letterale positivo: non può andare in trap.
fn by_literal(e: &TExpr) -> Option<(usize, i64)> {
    let TKind::Chain(first, rest) = &e.kind else {
        return None;
    };
    let (TKind::Var(v), [(BinOp::Div, _, d)]) = (&first.kind, rest.as_slice()) else {
        return None;
    };
    match d.kind {
        TKind::Int(d) if d > 0 && e.ty == Some(Type::Scalar(Scalar::I64)) => Some((*v, d)),
        _ => None,
    }
}

/// Senza chiamate né funzioni con effetti: rileggendo si ottiene lo stesso.
fn pure(e: &TExpr) -> bool {
    let mut yes = match &e.kind {
        TKind::Call(..)
        | TKind::Build(_)
        | TKind::Variant(..)
        | TKind::Else(..)
        | TKind::Try(_)
        | TKind::Payload { take: true, .. }
        | TKind::Array(_)
        | TKind::Move(_)
        | TKind::Extern(_)
        | TKind::Mut(_) => false,
        TKind::Builtin(b, _) => matches!(b, Builtin::Len | Builtin::ToF64 | Builtin::ToI64),
        _ => true,
    };
    e.each_child(&mut |c| yes &= pure(c));
    yes
}

/// Gli stessi alberi: stessa espressione, senza ragionare sull'algebra.
pub(super) fn same(a: &TExpr, b: &TExpr) -> bool {
    if a.ty != b.ty {
        return false;
    }
    let all =
        |x: &[TExpr], y: &[TExpr]| x.len() == y.len() && x.iter().zip(y).all(|p| same(p.0, p.1));
    match (&a.kind, &b.kind) {
        (TKind::Int(x), TKind::Int(y)) => x == y,
        (TKind::Float(x), TKind::Float(y)) => x.to_bits() == y.to_bits(),
        (TKind::Bool(x), TKind::Bool(y)) => x == y,
        (TKind::Var(x), TKind::Var(y)) => x == y,
        (TKind::Neg(x), TKind::Neg(y)) | (TKind::Not(x), TKind::Not(y)) => same(x, y),
        (TKind::Builtin(x, p), TKind::Builtin(y, q)) => *x == *y && all(p, q),
        (TKind::Place(p), TKind::Place(q)) => {
            p.var().is_some()
                && p.var() == q.var()
                && p.steps.len() == q.steps.len()
                && p.steps
                    .iter()
                    .zip(&q.steps)
                    .all(|(s, t)| match (&s.kind, &t.kind) {
                        (StepKind::Field(x), StepKind::Field(y)) => x == y,
                        (StepKind::Index(x), StepKind::Index(y))
                        | (StepKind::Byte(x), StepKind::Byte(y)) => same(x, y),
                        _ => false,
                    })
        }
        (TKind::Chain(f, r), TKind::Chain(g, q)) => {
            same(f, g)
                && r.len() == q.len()
                && r.iter().zip(q).all(|(x, y)| x.0 == y.0 && same(&x.2, &y.2))
        }
        _ => false,
    }
}

fn reads(e: &TExpr, var: usize) -> bool {
    let mut yes = false;
    e.accesses(&mut |v, _, _| yes |= v == var);
    yes
}

fn leaf_value(e: &TExpr) -> bool {
    matches!(
        e.kind,
        TKind::Int(_) | TKind::Float(_) | TKind::Bool(_) | TKind::Var(_)
    )
}

/// Vero se `e` si può calcolare anche quando il suo ramo non è quello preso.
fn speculable(e: &TExpr) -> bool {
    if leaf_value(e) {
        return true;
    }
    let TKind::Chain(first, rest) = &e.kind else {
        return false;
    };
    if e.ty == Some(Type::Scalar(Scalar::F64)) {
        return rest.len() <= 2
            && leaf_value(first)
            && rest.iter().all(|(op, _, x)| {
                matches!(op, BinOp::Add | BinOp::Sub | BinOp::Mul) && leaf_value(x)
            });
    }
    range::of_variable(e).is_some() || by_literal(e).is_some()
}

/// Un valore calcolato in anticipo e, se il calcolo normale potrebbe andare in
/// trap, la condizione in cui può farlo.
type Speculated = (Value, Option<Value>);

impl<'a> Gen<'a, '_> {
    /// Una lettura da array che qui non può andare in trap: indice già provato,
    /// e calcolato con conti che non possono andare in overflow.
    fn quiet_load(&self, e: &TExpr) -> bool {
        let TKind::Place(p) = &e.kind else {
            return false;
        };
        p.simple_element().is_some_and(|(_, i)| {
            self.proven.contains(&(i as *const TExpr))
                && (leaf_value(i) || self.exact.contains(&(i as *const TExpr)))
        })
    }

    fn speculable_here(&self, e: &TExpr) -> bool {
        speculable(e) || self.quiet_load(e)
    }

    /// `if a < b { x = a  i = k }`: ciò che il ramo assegna è già stato calcolato
    /// dalla condizione, con i suoi eventuali trap, oppure è una variabile o un
    /// letterale. Si valuta la condizione come sempre e si sceglie con `select`:
    /// trap e posizioni non possono cambiare. Con `else`, una sola variabile.
    fn select_reuse(
        &mut self,
        cond: &'a TExpr,
        body: &'a [TStmt],
        els: Option<&'a [TStmt]>,
    ) -> bool {
        let TKind::Chain(left, rest) = &cond.kind else {
            return false;
        };
        let [(op, pos, right)] = rest.as_slice() else {
            return false;
        };
        if !matches!(
            op,
            BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge
        ) || !matches!(left.ty, Some(Type::Scalar(_)))
            || !pure(cond)
            || power_test(cond).is_some()
        {
            return false;
        }
        // Le assegnazioni, nell'ordine: variabile e valore.
        let mut sets: Vec<(usize, &TExpr)> = Vec::new();
        let mut reused = false;
        for s in body {
            let TStmt::Assign { var, value: e, .. } = s else {
                return false;
            };
            let known = same(e, left) || same(e, right);
            if !matches!(self.f.locals[*var], Type::Scalar(_))
                || !(known || leaf_value(e))
                || sets.iter().any(|&(v, _)| v == *var || reads(e, v))
            {
                return false;
            }
            reused |= known && !leaf_value(e);
            sets.push((*var, e));
        }
        let other = match els {
            None => None,
            Some(
                [TStmt::Assign {
                    var: v, value: e, ..
                }],
            ) if sets.len() == 1 && *v == sets[0].0 => {
                if !(same(e, left) || same(e, right) || leaf_value(e)) {
                    return false;
                }
                reused |= !leaf_value(e);
                Some(e)
            }
            Some(_) => return false,
        };
        // Una sola variabile con valori semplici: ci pensa già la strada solita.
        if sets.is_empty() || (sets.len() == 1 && !reused) {
            return false;
        }

        // Come in un'intestazione: i temporanei della condizione si liberano qui.
        let mark = self.temps.len();
        let a = self.scalar(left);
        let b = self.scalar(right);
        let c = if left.ty == Some(Type::Scalar(Scalar::F64)) {
            self.float_op(*op, a, b)
        } else {
            self.int_op(*op, a, b, *pos)
        };
        let value = |g: &mut Self, e: &TExpr| {
            if same(e, left) {
                a
            } else if same(e, right) {
                b
            } else {
                g.scalar(e)
            }
        };
        let values: Vec<(usize, Value, Value)> = sets
            .iter()
            .map(|&(var, e)| {
                let yes = value(self, e);
                let no = match other {
                    Some(e) => value(self, e),
                    None => self.use_var(var)[0],
                };
                (var, yes, no)
            })
            .collect();
        self.release_temps(mark);
        for (var, yes, no) in values {
            let v = self.b.ins().select(c, yes, no);
            self.shared.hints.unpredictable.insert(v);
            self.def_var(var, &[v]);
        }
        true
    }

    /// `halved` è `(n, d)` se la condizione dice che `n` è multiplo di `d`.
    fn speculate(&mut self, e: &'a TExpr, halved: Option<(usize, i64)>) -> Speculated {
        if leaf_value(e) || self.quiet_load(e) {
            return (self.scalar(e), None);
        }
        if let Some((v, k)) = self.counter_step(e) {
            let v = self.use_var(v)[0];
            return (self.b.ins().iadd_imm_s(v, k), None);
        }
        if let Some(l) = self.safe_linear(e) {
            return (l.emit(self), None);
        }
        if e.ty == Some(Type::Scalar(Scalar::F64)) {
            // Le operazioni su `f64` non vanno mai in trap.
            return (self.scalar(e), None);
        }
        if let Some((v, d)) = by_literal(e) {
            let x = self.use_var(v)[0];
            let q = if halved == Some((v, d)) {
                // Divisione esatta per una potenza di due, anche se negativo.
                // Come nel codice normale: due strade uguali LLVM le unisce.
                let k = i64::from(d.trailing_zeros());
                if matches!(self.free_at((e, 0)), Some(bounds::Free::Shift(_))) {
                    self.b.ins().ushr_imm_u(x, k)
                } else {
                    self.b.ins().sshr_imm_u(x, k)
                }
            } else {
                self.b.ins().sdiv_imm_s(x, d)
            };
            return (q, None);
        }
        let l = range::of_variable(e).expect("`speculable` lo garantisce");
        // Conta ciò che si sa nel ramo di `e`: se non è quello preso, il valore non
        // si usa.
        let known = self.shared.known.vars.get(&(e as *const TExpr));
        if known.is_some_and(|&r| l.covers(r)) {
            return (l.emit(self), None);
        }
        (l.emit(self), l.outside(self))
    }

    /// Emette l'`if` senza salti e ritorna `true`, se ha la forma ammessa.
    pub(super) fn select_if(
        &mut self,
        arms: &'a [(TExpr, TBlock)],
        els: Option<&'a [TStmt]>,
    ) -> bool {
        let [(cond, body)] = arms else {
            return false;
        };
        if self.select_reuse(cond, body, els) {
            return true;
        }
        let [TStmt::Assign {
            var, value: yes, ..
        }] = body.as_slice()
        else {
            return false;
        };
        let var = *var;
        if !matches!(self.f.locals[var], Type::Scalar(_)) {
            return false;
        }
        let no = match els {
            None => None,
            Some(
                [TStmt::Assign {
                    var: v, value: e, ..
                }],
            ) if *v == var => Some(e),
            Some(_) => return false,
        };
        if !self.speculable_here(yes) || no.is_some_and(|e| !self.speculable_here(e)) {
            return false;
        }
        let halved = power_test(cond)
            .filter(|t| !t.2)
            .and_then(|(x, mask, _)| match x.kind {
                TKind::Var(v) => Some((v, mask.wrapping_add(1))),
                _ => None,
            });

        let c = self.header(cond);
        let old = self.use_var(var)[0];
        let (a, bad_a) = self.speculate(yes, halved);
        let (b, bad_b) = match no {
            Some(e) => self.speculate(e, None),
            None => (old, None),
        };
        // Con un solo valore in dubbio, un primo confronto più semplice.
        let first = match (bad_a, bad_b) {
            (Some(_), None) => range::of_variable(yes),
            (None, Some(_)) => no.and_then(range::of_variable),
            _ => None,
        }
        .and_then(|l| l.beyond(self));
        // Prudente: basta che uno dei due sia in dubbio.
        let bad = match (bad_a, bad_b) {
            (Some(x), Some(y)) => Some(self.b.ins().bor(x, y)),
            (x, y) => x.or(y),
        };
        let Some(bad) = bad else {
            let v = self.b.ins().select(c, a, b);
            self.shared.hints.unpredictable.insert(v);
            self.def_var(var, &[v]);
            return true;
        };

        let slow = self.b.create_block();
        let fine = self.b.create_block();
        let done = self.b.create_block();
        self.b.set_cold_block(slow);
        if let Some(beyond) = first {
            // I numeri non negativi passano con un confronto solo; gli altri, per i
            // quali la strada veloce resta la stessa, con due.
            let below = self.b.create_block();
            self.b.set_cold_block(below);
            self.branch(beyond, below, fine);
            self.b.switch_to_block(below);
        }
        self.branch(bad, slow, fine);
        // Il codice normale: calcola solo il ramo preso, con i suoi trap, e prosegue.
        self.b.switch_to_block(slow);
        let taken = self.b.create_block();
        let other = self.b.create_block();
        self.b.set_cold_block(taken);
        self.b.set_cold_block(other);
        self.branch(c, taken, other);
        for (block, e) in [(taken, Some(yes)), (other, no)] {
            self.b.switch_to_block(block);
            if let Some(e) = e {
                let v = self.expr(e);
                self.def_var(var, &v);
            } else {
                self.def_var(var, &[old]);
            }
            self.jump(done);
        }
        self.b.switch_to_block(fine);
        let v = self.b.ins().select(c, a, b);
        self.shared.hints.unpredictable.insert(v);
        self.def_var(var, &[v]);
        self.jump(done);
        self.b.switch_to_block(done);
        true
    }
}
