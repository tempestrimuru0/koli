//! Cicli `f64` elemento per elemento eseguiti a gruppi di quattro, con due `F64X2`.
//!
//! È ammesso solo `for j in lo..hi { A[I] = E }` con `A: [f64]`, dove `E` usa
//! letterali e variabili `f64`, letture `B[I]` e `+ - * /`, e `I` è `j`, `base + j`
//! o `j + x` con `base` e `x` interi invarianti. Ogni lettura da `A` ha lo stesso
//! indice della scrittura: due variabili array diverse, di cui una scrivibile, non
//! condividono mai memoria, quindi non ci sono altre sovrapposizioni.
//!
//! Prima di entrare si controlla, senza trap, tutto ciò che il ciclo normale
//! controllerebbe a ogni giro; al primo dubbio il ciclo normale fa tutto da solo.
//! Stessi bit: solo operazioni elemento per elemento, nello stesso ordine.

use std::collections::HashMap;

use super::*;

/// Byte di un gruppo di quattro `f64`.
const GROUP: i64 = 32;

/// La parte di un indice che non dipende da `j`.
#[derive(Clone, Copy)]
enum Base<'a> {
    Zero,
    /// `x` di `j + x`.
    Term(&'a TExpr),
    /// `a + b - c` di `a + b - c + j`: il primo termine e gli altri con il segno.
    Sum(&'a TExpr, &'a [(BinOp, u32, TExpr)]),
}

/// Un accesso `B[I]`.
#[derive(Clone, Copy)]
struct Access<'a> {
    array: usize,
    index: &'a TExpr,
    base: Base<'a>,
}

struct Plan<'a> {
    value: &'a TExpr,
    /// Il primo accesso è la scrittura; gli altri hanno indici o array diversi.
    accesses: Vec<Access<'a>>,
}

/// Intero invariante: letterali, variabili diverse da `j`, `+ - *`.
fn invariant(e: &TExpr, j: usize) -> bool {
    match &e.kind {
        TKind::Int(_) => true,
        TKind::Var(v) => *v != j,
        TKind::Chain(first, rest) => {
            invariant(first, j)
                && rest.iter().all(|(op, _, x)| {
                    matches!(op, BinOp::Add | BinOp::Sub | BinOp::Mul) && invariant(x, j)
                })
        }
        _ => false,
    }
}

/// `j`, `base + j` con `j` ultimo addendo, o `j + x`.
fn affine(e: &TExpr, j: usize) -> Option<Base<'_>> {
    let is_j = |e: &TExpr| matches!(e.kind, TKind::Var(v) if v == j);
    if is_j(e) {
        return Some(Base::Zero);
    }
    let TKind::Chain(first, rest) = &e.kind else {
        return None;
    };
    let ((last_op, _, last), before) = rest.split_last()?;
    if *last_op != BinOp::Add {
        return None;
    }
    if is_j(last) {
        let sum = invariant(first, j)
            && before
                .iter()
                .all(|(op, _, x)| matches!(op, BinOp::Add | BinOp::Sub) && invariant(x, j));
        return sum.then_some(Base::Sum(first, before));
    }
    (before.is_empty() && is_j(first) && invariant(last, j)).then_some(Base::Term(last))
}

/// Gli stessi alberi: stessa espressione, senza ragionare sull'algebra.
pub(super) fn same(a: &TExpr, b: &TExpr) -> bool {
    match (&a.kind, &b.kind) {
        (TKind::Int(x), TKind::Int(y)) => x == y,
        (TKind::Var(x), TKind::Var(y)) => x == y,
        (TKind::Chain(f, r), TKind::Chain(g, q)) => {
            same(f, g)
                && r.len() == q.len()
                && r.iter().zip(q).all(|(x, y)| x.0 == y.0 && same(&x.2, &y.2))
        }
        _ => false,
    }
}

const F64: Option<Type> = Some(Type::Scalar(Scalar::F64));

/// Vero se `e` è un'espressione ammessa; raccoglie le letture dagli array.
fn elementwise<'a>(e: &'a TExpr, j: usize, accesses: &mut Vec<Access<'a>>) -> bool {
    if e.ty != F64 {
        return false;
    }
    match &e.kind {
        TKind::Float(_) | TKind::Var(_) => true,
        TKind::Neg(x) => elementwise(x, j, accesses),
        TKind::Place(p) => {
            let Some((array, index)) = p.simple_element() else {
                return false;
            };
            let Some(base) = affine(index, j) else {
                return false;
            };
            accesses.push(Access { array, index, base });
            true
        }
        TKind::Chain(first, rest) => {
            elementwise(first, j, accesses)
                && rest.iter().all(|(op, _, x)| {
                    matches!(op, BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div)
                        && elementwise(x, j, accesses)
                })
        }
        _ => false,
    }
}

fn plan<'a>(f: &TFunc, j: usize, body: &'a [TStmt]) -> Option<Plan<'a>> {
    let [TStmt::Store { place, value, .. }] = body else {
        return None;
    };
    // Un campo di un array di struct non è un elemento contiguo: serve proprio
    // un elemento `f64` di una variabile.
    let (array, index) = place.simple_element()?;
    if value.ty != F64 || !matches!(f.locals[array], Type::Array(_)) {
        return None;
    }
    let mut accesses = vec![Access {
        array,
        index,
        base: affine(index, j)?,
    }];
    if !elementwise(value, j, &mut accesses) {
        return None;
    }
    let mut unique: Vec<Access> = Vec::new();
    for a in accesses {
        if !unique
            .iter()
            .any(|u| u.array == a.array && same(u.index, a.index))
        {
            unique.push(a);
        }
    }
    Some(Plan {
        value,
        accesses: unique,
    })
}

/// Valori preparati prima del ciclo: costanti e variabili ripetute nei due posti.
type Splats = HashMap<*const TExpr, Value>;
/// Indirizzo dell'elemento corrente di ogni accesso.
type Pointers<'a> = Vec<(Access<'a>, Value)>;

impl<'a> Gen<'a, '_> {
    /// Se il ciclo è ammesso, emette quello vettoriale e ritorna il valore di `j`
    /// da cui il ciclo normale deve proseguire: `lo` se i controlli falliscono.
    pub(super) fn vector_for(
        &mut self,
        j: usize,
        lo: Value,
        end: Value,
        body: &'a [TStmt],
    ) -> Option<Value> {
        let plan = plan(self.f, j, body)?;
        let (count, overflow) = self.b.ins().ssub_overflow(end, lo);
        let few = self.b.ins().icmp_imm_s(IntCC::SignedLessThan, count, 4);
        let mut bad = self.b.ins().bor(overflow, few);
        // Di ogni accesso il primo elemento e quello oltre l'ultimo stanno nell'array.
        let mut firsts = Vec::with_capacity(plan.accesses.len());
        for &access in &plan.accesses {
            let base = self.base_value(access.base, &mut bad);
            let (first, o1) = self.b.ins().sadd_overflow(base, lo);
            let (last, o2) = self.b.ins().sadd_overflow(base, end);
            let array = self.use_var(access.array);
            let negative = self.b.ins().icmp_imm_s(IntCC::SignedLessThan, first, 0);
            let beyond = self.b.ins().icmp(IntCC::SignedGreaterThan, last, array[1]);
            for flag in [o1, o2, negative, beyond] {
                bad = self.b.ins().bor(bad, flag);
            }
            let offset = self.b.ins().ishl_imm_u(first, 3);
            firsts.push((access, self.b.ins().iadd(array[0], offset)));
            // La zona letta dall'array scritto coincide con quella scritta, o ne
            // sta lontana almeno quanto è lunga. La scrittura è il primo accesso.
            let write = plan.accesses[0];
            if access.array == write.array && !same(access.index, write.index) {
                let gap = self.b.ins().isub(firsts[0].1, firsts[firsts.len() - 1].1);
                let bytes = self.b.ins().ishl_imm_u(count, 3);
                let shifted = self.b.ins().iadd(gap, bytes);
                let width = self.b.ins().iadd(bytes, bytes);
                // `-bytes < gap < bytes` e `gap != 0`.
                let near = self.b.ins().icmp(IntCC::UnsignedLessThan, shifted, width);
                let edge = self.b.ins().icmp_imm_s(IntCC::NotEqual, shifted, 0);
                let moved = self.b.ins().icmp_imm_s(IntCC::NotEqual, gap, 0);
                let near = self.b.ins().band(near, edge);
                let overlap = self.b.ins().band(near, moved);
                bad = self.b.ins().bor(bad, overlap);
            }
        }

        let fast = self.b.create_block();
        let header = self.b.create_block();
        let inside = self.b.create_block();
        let out = self.b.create_block();
        let resume = self.b.append_block_param(out, types::I64);
        self.b
            .ins()
            .brif(bad, out, &[BlockArg::Value(lo)], fast, NO_ARGS);

        self.b.switch_to_block(fast);
        if self.count_simd {
            self.call(self.rt.count_simd, &[]);
        }
        let done = self.b.ins().band_imm_s(count, -4);
        let bytes = self.b.ins().ishl_imm_u(done, 3);
        let stop = self.b.ins().iadd(lo, done);
        let offset = self.b.declare_var(types::I64);
        let zero = self.int(0);
        self.b.def_var(offset, zero);
        let mut splats = Splats::new();
        self.splats(plan.value, &mut splats);
        self.jump(header);

        self.b.switch_to_block(header);
        let current = self.b.use_var(offset);
        let more = self.b.ins().icmp(IntCC::SignedLessThan, current, bytes);
        self.b
            .ins()
            .brif(more, inside, NO_ARGS, out, &[BlockArg::Value(stop)]);

        self.b.switch_to_block(inside);
        let at: Pointers = firsts
            .iter()
            .map(|&(a, p)| (a, self.b.ins().iadd(p, current)))
            .collect();
        for half in [0, 16] {
            let v = self.vector(plan.value, &at, &splats, half);
            self.b.ins().store(vector_flags(), v, at[0].1, half);
        }
        let next = self.b.ins().iadd_imm_s(current, GROUP);
        self.b.def_var(offset, next);
        self.jump(header);

        self.b.switch_to_block(out);
        Some(resume)
    }

    fn base_value(&mut self, base: Base<'a>, bad: &mut Value) -> Value {
        match base {
            Base::Zero => self.int(0),
            Base::Term(x) => self.quiet(x, bad),
            Base::Sum(first, rest) => {
                let first = self.quiet(first, bad);
                self.quiet_chain(first, rest, bad)
            }
        }
    }

    fn quiet_chain(
        &mut self,
        mut acc: Value,
        rest: &[(BinOp, u32, TExpr)],
        bad: &mut Value,
    ) -> Value {
        for (op, _, x) in rest {
            let x = self.quiet(x, bad);
            let (result, overflow) = match op {
                BinOp::Add => self.b.ins().sadd_overflow(acc, x),
                BinOp::Sub => self.b.ins().ssub_overflow(acc, x),
                _ => self.b.ins().smul_overflow(acc, x),
            };
            *bad = self.b.ins().bor(*bad, overflow);
            acc = result;
        }
        acc
    }

    /// Un intero invariante, senza trap: l'overflow accende `bad`.
    fn quiet(&mut self, e: &TExpr, bad: &mut Value) -> Value {
        match &e.kind {
            TKind::Int(v) => self.int(*v),
            TKind::Var(v) => self.use_var(*v)[0],
            TKind::Chain(first, rest) => {
                let first = self.quiet(first, bad);
                self.quiet_chain(first, rest, bad)
            }
            _ => unreachable!("`invariant` lo esclude"),
        }
    }

    fn splats(&mut self, e: &TExpr, out: &mut Splats) {
        let scalar = match &e.kind {
            TKind::Float(v) => self.b.ins().f64const(*v),
            TKind::Var(v) => self.use_var(*v)[0],
            TKind::Neg(x) => return self.splats(x, out),
            TKind::Chain(first, rest) => {
                self.splats(first, out);
                for (_, _, x) in rest {
                    self.splats(x, out);
                }
                return;
            }
            _ => return,
        };
        let wide = self.b.ins().splat(types::F64X2, scalar);
        out.insert(e, wide);
    }

    fn vector(&mut self, e: &TExpr, at: &Pointers, splats: &Splats, half: i32) -> Value {
        match &e.kind {
            TKind::Place(p) => {
                let (array, index) = p.simple_element().expect("accesso raccolto");
                let pointer = at
                    .iter()
                    .find(|(a, _)| a.array == array && same(a.index, index))
                    .expect("accesso raccolto")
                    .1;
                self.b
                    .ins()
                    .load(types::F64X2, vector_flags(), pointer, half)
            }
            TKind::Neg(x) => {
                let v = self.vector(x, at, splats, half);
                self.b.ins().fneg(v)
            }
            TKind::Chain(first, rest) => {
                let mut acc = self.vector(first, at, splats, half);
                for (op, _, x) in rest {
                    let x = self.vector(x, at, splats, half);
                    acc = match op {
                        BinOp::Add => self.b.ins().fadd(acc, x),
                        BinOp::Sub => self.b.ins().fsub(acc, x),
                        BinOp::Mul => self.b.ins().fmul(acc, x),
                        _ => self.b.ins().fdiv(acc, x),
                    };
                }
                acc
            }
            _ => splats[&(e as *const TExpr)],
        }
    }
}

/// I dati sono allineati a 8 byte, non a 16: non si dichiara mai l'allineamento.
fn vector_flags() -> MemFlagsData {
    MemFlagsData::new().with_notrap()
}
