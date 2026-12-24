//! `for k in lo..hi { if a[k] { c = c + 1 } }` su `a: [bool]`: i `true` li conta
//! il runtime. Come per i cicli vettoriali, si controlla tutto prima e nel dubbio
//! il ciclo normale fa da solo.

use super::*;

/// `(a, c)` se il corpo ha quella forma.
fn plan(f: &TFunc, k: usize, body: &[TStmt]) -> Option<(usize, usize)> {
    let [TStmt::If(arms, None)] = body else {
        return None;
    };
    let [(cond, inner)] = arms.as_slice() else {
        return None;
    };
    let [TStmt::Assign {
        var: c, value: e, ..
    }] = inner.as_slice()
    else {
        return None;
    };
    let TKind::Place(p) = &cond.kind else {
        return None;
    };
    // `a[k]` di tipo `bool`, con `a` una variabile: quindi `a: [bool]`.
    let (array, index) = p.simple_element()?;
    if !matches!(index.kind, TKind::Var(v) if v == k)
        || cond.ty != Some(Type::Scalar(Scalar::Bool))
        || !matches!(f.locals[array], Type::Array(_))
    {
        return None;
    }
    let TKind::Chain(first, rest) = &e.kind else {
        return None;
    };
    let [(BinOp::Add, _, one)] = rest.as_slice() else {
        return None;
    };
    let counted =
        matches!(first.kind, TKind::Var(v) if v == *c) && matches!(one.kind, TKind::Int(1));
    counted.then_some((array, *c))
}

impl<'a> Gen<'a, '_> {
    /// Se il ciclo è ammesso, lo conta e ritorna il valore di `k` da cui il ciclo
    /// normale deve proseguire: `hi` se ha fatto tutto, `lo` se non ha fatto nulla.
    pub(super) fn count_for(
        &mut self,
        k: usize,
        lo: Value,
        hi: Value,
        body: &'a [TStmt],
    ) -> Option<Value> {
        let (array, c) = plan(self.f, k, body)?;
        let a = self.use_var(array);
        let old = self.use_var(c)[0];
        let negative = self.b.ins().icmp_imm_s(IntCC::SignedLessThan, lo, 0);
        let beyond = self.b.ins().icmp(IntCC::SignedGreaterThan, hi, a[1]);
        let empty = self.b.ins().icmp(IntCC::SignedGreaterThanOrEqual, lo, hi);
        // Con `c` fin qui, la somma non va in overflow.
        let large = self
            .b
            .ins()
            .icmp_imm_s(IntCC::SignedGreaterThan, old, 1 << 61);
        let mut bad = negative;
        for flag in [beyond, empty, large] {
            bad = self.b.ins().bor(bad, flag);
        }
        let fast = self.b.create_block();
        let out = self.b.create_block();
        let resume = self.b.append_block_param(out, types::I64);
        self.b
            .ins()
            .brif(bad, out, &[BlockArg::Value(lo)], fast, NO_ARGS);
        self.b.switch_to_block(fast);
        let from = self.b.ins().iadd(a[0], lo);
        let len = self.b.ins().isub(hi, lo);
        let found = self.call(self.rt.count_true, &[from, len])[0];
        let new = self.b.ins().iadd(old, found);
        self.def_var(c, &[new]);
        self.b.ins().jump(out, &[BlockArg::Value(hi)]);
        self.b.switch_to_block(out);
        Some(resume)
    }
}
