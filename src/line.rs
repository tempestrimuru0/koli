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
