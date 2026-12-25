//! Nel tratto di codice senza diramazioni (i soli salti sono quelli ai
//! trap) lo stesso conto e lo stesso controllo si fanno una volta, e la
//! moltiplicazione per una costante si controlla con un confronto solo.

use std::collections::{HashMap, HashSet};

use cranelift::codegen::ir::{InstructionData, Opcode, ValueDef};

use super::*;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Key {
    Const(i64),
    Val(Value),
}

/// Ciò che è già stato calcolato e controllato dall'inizio del tratto.
#[derive(Default)]
pub(super) struct Line {
    /// L'ultimo blocco del tratto: in un altro blocco si dimentica tutto.
    pub(super) tail: Option<Block>,
    results: HashMap<(u8, Key, Key), Value>,
    /// `(lunghezza, indice)` già controllati.
    checked: HashSet<(Value, Key)>,
    /// Valori che hanno superato un controllo di limite: stanno in `0..2^48`.
    bounded: HashSet<Value>,
}

/// Una somma di un indice fatta senza controllo: operazione, addendi, posizione e
/// risultato.
pub(super) struct Pending {
    op: BinOp,
    a: Value,
    b: Value,
    pos: u32,
    r: Value,
}

/// Passi che, sommati a un indice valido, non possono andare in overflow.
const SMALL_STEP: i64 = 1 << 32;

impl Gen<'_, '_> {
    fn sync(&mut self) {
        let current = self.b.current_block();
        if self.line.tail != current {
            self.line.results.clear();
            self.line.checked.clear();
            self.line.bounded.clear();
            self.line.tail = current;
        }
    }

    pub(super) fn const_of(&self, v: Value) -> Option<i64> {
        let ValueDef::Result(inst, 0) = self.b.func.dfg.value_def(v) else {
            return None;
        };
        match self.b.func.dfg.insts[inst] {
            InstructionData::UnaryImm {
                opcode: Opcode::Iconst,
                imm,
            } => Some(imm.bits()),
            _ => None,
        }
    }

    fn key(&self, v: Value) -> Key {
        match self.const_of(v) {
            Some(k) if self.b.func.dfg.value_type(v) == types::I64 => Key::Const(k),
            _ => Key::Val(v),
        }
    }

    /// Vero se `(len, index)` è già stato controllato in questo tratto.
    pub(super) fn checked(&mut self, len: Value, index: Value) -> bool {
        self.sync();
        self.line.checked.contains(&(len, self.key(index)))
    }

    /// Da chiamare subito dopo il controllo.
    pub(super) fn record_check(&mut self, len: Value, index: Value) {
        self.sync();
        let key = self.key(index);
        self.line.checked.insert((len, key));
        self.line.bounded.insert(index);
    }

    /// Un indice le cui somme si controllano insieme al limite: se una va in overflow
    /// il risultato non è un indice valido, e il ramo freddo rifà i conti.
    pub(super) fn index(&mut self, e: &TExpr) -> Value {
        let at = e as *const TExpr;
        let fused = self.shared.known.fused.contains(&at)
            && !self.exact.contains(&at)
            && self.counter_step(e).is_none()
            && self.safe_linear(e).is_none();
        let TKind::Chain(first, rest) = &e.kind else {
            return self.scalar(e);
        };
        if !fused {
            return self.scalar(e);
        }
        let mut open = Vec::new();
        let mut acc = self.scalar(first);
        for (n, (op, pos, x)) in rest.iter().enumerate() {
            let b = self.scalar(x);
            let free = self.free_at((at, n));
            acc = if !open.is_empty() && free.is_some() {
                // `far` ammette qui solo somme. Quella prima può aver già traboccato:
                // niente promesse a LLVM su ciò che ne deriva.
                if *op == BinOp::Add {
                    self.b.ins().iadd(acc, b)
                } else {
                    self.b.ins().isub(acc, b)
                }
            } else if let Some(free) = free {
                self.free_op(free, *op, acc, b, *pos)
            } else if !matches!(op, BinOp::Add | BinOp::Sub) {
                self.int_op(*op, acc, b, *pos)
            } else if let Some(r) = self.computed(*op, acc, b) {
                r
            } else {
                let r = if *op == BinOp::Add {
                    self.b.ins().iadd(acc, b)
                } else {
                    self.b.ins().isub(acc, b)
                };
                let (a, pos) = (acc, *pos);
                open.push(Pending {
                    op: *op,
                    a,
                    b,
                    pos,
                    r,
                });
                r
            };
        }
        if !open.is_empty() {
            self.pending.insert(acc, open);
        }
        acc
    }

    /// Il risultato di un conto già controllato in questo tratto.
    fn computed(&mut self, op: BinOp, a: Value, b: Value) -> Option<Value> {
        self.sync();
        let key = (op as u8, self.key(a), self.key(b));
        self.line.results.get(&key).copied()
    }

    /// I conti lasciati aperti da `index`, controllati uno per uno nell'ordine.
    pub(super) fn settle(&mut self, open: &[Pending]) {
        for p in open {
            self.checked_int(p.op, p.a, p.b, p.pos);
        }
    }

    /// Il limite di un indice con somme aperte.
    pub(super) fn check_open(&mut self, i: Value, len: Value, open: &[Pending], pos: u32) {
        self.sync();
        let out = self.b.ins().icmp(IntCC::UnsignedGreaterThanOrEqual, i, len);
        let bad = self.b.create_block();
        let ok = self.b.create_block();
        self.b.set_cold_block(bad);
        self.branch(out, bad, ok);
        self.b.switch_to_block(bad);
        self.b.seal_block(bad);
        self.settle(open);
        if let Some(last) = self.b.current_block() {
            self.b.set_cold_block(last);
        }
        let args = [self.int(T_INDEX), self.int(i64::from(pos))];
        self.call(self.rt.trap, &args);
        self.b.ins().trap(TrapCode::user(1).expect("codice"));
        self.b.switch_to_block(ok);
        self.b.seal_block(ok);
        self.line.tail = Some(ok);
        // Il limite è passato: nessuna somma è andata in overflow.
        for p in open {
            let key = (p.op as u8, self.key(p.a), self.key(p.b));
            self.line.results.insert(key, p.r);
        }
        self.record_check(len, i);
    }

    /// `a op b` con `+ - *` su `i64` e trap in caso di overflow.
    pub(super) fn line_int(&mut self, op: BinOp, a: Value, b: Value, pos: u32) -> Value {
        self.sync();
        let key = (op as u8, self.key(a), self.key(b));
        if let Some(&r) = self.line.results.get(&key) {
            return r;
        }
        let r = self.line_compute(op, a, b, pos);
        self.sync();
        self.line.results.insert(key, r);
        r
    }

    fn line_compute(&mut self, op: BinOp, a: Value, b: Value, pos: u32) -> Value {
        let (ka, kb) = (self.const_of(a), self.const_of(b));
        if matches!(op, BinOp::Add | BinOp::Sub) {
            if let Some(k) = kb.filter(|k| (-SMALL_STEP..=SMALL_STEP).contains(k)) {
                if self.line.bounded.contains(&a) {
                    let k = if op == BinOp::Add { k } else { -k };
                    let r = self.b.ins().iadd_imm_s(a, k);
                    self.shared.hints.nsw.insert(r);
                    return r;
                }
            }
        }
        if op == BinOp::Mul {
            let factor = match (ka, kb) {
                (None, Some(k)) => Some((a, k)),
                (Some(k), None) => Some((b, k)),
                _ => None,
            };
            if let Some((x, k)) = factor.filter(|&(_, k)| (2..=i64::from(i32::MAX)).contains(&k)) {
                // `lo <= x <= hi` in un solo confronto senza segno.
                let (lo, hi) = (i64::MIN / k, i64::MAX / k);
                let from = self.b.ins().iadd_imm_s(x, -lo);
                let out = self
                    .b
                    .ins()
                    .icmp_imm_u(IntCC::UnsignedGreaterThan, from, hi - lo);
                self.trap_if(out, T_OVERFLOW, pos);
                let r = self.b.ins().imul_imm_s(x, k);
                self.shared.hints.nsw.insert(r);
                return r;
            }
        }
        self.checked_int(op, a, b, pos)
    }
}
