//! `slice(s, a, b)` nel codice generato quando il risultato è una stringa corta.
//!
//! Da un testo lungo bastano due letture di 8 byte: quella che finisce in `b` e, da 8
//! byte in su, quella che comincia in `a`. La prima può cominciare prima dei dati,
//! nell'intestazione del blocco, ma nessuna va oltre `b`: i blocchi non hanno bisogno
//! di margine in fondo.

use super::view::View;
use super::*;

/// Lunghezza della fetta quando si legge dal programma: due letterali, o `b`
/// scritto come `a + k`. Allora vale anche `a <= b`, salvo `a` negativo.
fn known_len(a: &TExpr, b: &TExpr) -> Option<i64> {
    if let (TKind::Int(x), TKind::Int(y)) = (&a.kind, &b.kind) {
        return y.checked_sub(*x).filter(|n| *n >= 0);
    }
    let TKind::Chain(first, rest) = &b.kind else {
        return None;
    };
    match rest.as_slice() {
        [(BinOp::Add, _, k)] if simd::same(first, a) => match k.kind {
            TKind::Int(k) if k >= 0 => Some(k),
            _ => None,
        },
        _ => None,
    }
}

/// Gli estremi e la lunghezza di una fetta di al più `SMALL` byte, già controllati.
#[derive(Clone, Copy)]
struct Cut {
    a: Value,
    b: Value,
    n: Value,
    /// Se `n` si conosce, se passa gli 8 byte.
    wide: Option<bool>,
}

impl Gen<'_, '_> {
    pub(super) fn slice(&mut self, args: &[TExpr], pos: u32) -> Vec<Value> {
        let known = known_len(&args[1], &args[2]);
        let s = self.text(&args[0]);
        let a = self.scalar(&args[1]);
        let b = self.scalar(&args[2]);
        let at = self.int(i64::from(pos));
        let small = SMALL as i64;
        if known.is_some_and(|n| n > small) {
            return self.call_text(self.rt.slice, &[s[0], s[1], a, b, at]);
        }
        let view = match args[0].kind {
            TKind::Var(v) => self.views.get(&v).copied(),
            _ => None,
        };
        let len = match view {
            Some(view) => view.len,
            None => self.str_len(s),
        };
        // Senza segno: `a <= b <= len` esclude anche i numeri negativi.
        let after = self.b.ins().icmp(IntCC::UnsignedGreaterThan, a, b);
        let out = self.b.ins().icmp(IntCC::UnsignedGreaterThan, b, len);
        let bad = self.b.ins().bor(after, out);
        if let Some(n) = known {
            self.trap_if(bad, T_SLICE, pos);
            let wide = Some(n >= 8);
            let n = self.int(n);
            return self.short_slice(s, view, Cut { a, b, n, wide }).to_vec();
        }
        // Fetta lunga o indici sbagliati: la chiamata, che dà il trap.
        let n = self.b.ins().isub(b, a);
        let long = self
            .b
            .ins()
            .icmp_imm_u(IntCC::UnsignedGreaterThan, n, small);
        let slow = self.b.ins().bor(bad, long);
        let quick = self.b.create_block();
        let call = self.b.create_block();
        let done = self.b.create_block();
        let result = [PTR, types::I64].map(|t| self.b.append_block_param(done, t));
        self.branch(slow, call, quick);
        self.b.switch_to_block(quick);
        let wide = None;
        let words = self.short_slice(s, view, Cut { a, b, n, wide });
        self.b.ins().jump(done, &words.map(BlockArg::Value));
        self.b.switch_to_block(call);
        let words = self.call_text(self.rt.slice, &[s[0], s[1], a, b, at]);
        let words: Vec<BlockArg> = words.into_iter().map(BlockArg::Value).collect();
        self.b.ins().jump(done, &words);
        self.b.switch_to_block(done);
        result.to_vec()
    }

    fn short_slice(&mut self, s: Text, view: Option<View>, cut: Cut) -> Text {
        let [word, tail] = if let Some(view) = view {
            self.cut_memory(view.ptr, 0, cut)
        } else {
            let short = self.b.create_block();
            let long = self.b.create_block();
            let done = self.b.create_block();
            let words = [types::I64; 2].map(|t| self.b.append_block_param(done, t));
            self.by_form(s, short, long);
            self.b.switch_to_block(short);
            let cut_words = self.cut_words(s, cut);
            self.b.ins().jump(done, &cut_words.map(BlockArg::Value));
            self.b.switch_to_block(long);
            let cut_words = self.cut_memory(s[0], DATA as i32, cut);
            self.b.ins().jump(done, &cut_words.map(BlockArg::Value));
            self.b.switch_to_block(done);
            words
        };
        let len = self.b.ins().ishl_imm_u(cut.n, 56);
        [word, self.b.ins().bor(tail, len)]
    }

    /// `yes` se la fetta passa gli 8 byte, altrimenti `no`.
    fn if_wide(&mut self, cut: Cut, yes: Value, no: Value) -> Value {
        match cut.wide {
            Some(true) => yes,
            Some(false) => no,
            None => {
                let wide = self.b.ins().band_imm_s(cut.n, 8);
                self.b.ins().select(wide, yes, no)
            }
        }
    }

    /// I byte `a..b` che cominciano in `base + data`, senza la lunghezza.
    fn cut_memory(&mut self, base: Value, data: i32, cut: Cut) -> Text {
        let zero = self.int(0);
        let end = self.b.ins().iadd(base, cut.b);
        // Gli ultimi `n % 8` byte: due scorrimenti, perché con 0 sarebbero 64 bit.
        let last = self.word_before(end, data);
        let last = self.b.ins().ushr_imm_u(last, 8);
        let rest = self.b.ins().band_imm_s(cut.n, 7);
        let seven = self.int(7);
        let drop = self.b.ins().isub(seven, rest);
        let drop = self.b.ins().ishl_imm_u(drop, 3);
        let last = self.b.ins().ushr(last, drop);
        if cut.wide == Some(false) {
            return [last, zero];
        }
        // I primi 8; con una fetta più corta si rilegge la parola di prima.
        let first = self.b.ins().iadd_imm_s(cut.a, 8);
        let first = self.b.ins().iadd(base, first);
        let first = self.if_wide(cut, first, end);
        let first = self.word_before(first, data);
        [
            self.if_wide(cut, first, last),
            self.if_wide(cut, last, zero),
        ]
    }

    /// Gli 8 byte che finiscono in `end + data`.
    fn word_before(&mut self, end: Value, data: i32) -> Value {
        self.tag_text(end);
        // Di solito non è allineato.
        let flags = MemFlagsData::new().with_notrap();
        self.b.ins().load(types::I64, flags, end, data - 8)
    }

    /// Come `cut_memory`, da una stringa corta: le due parole scorrono di `a` byte e
    /// poi se ne tengono `n`.
    fn cut_words(&mut self, s: Text, cut: Cut) -> Text {
        let zero = self.int(0);
        let tail = self.b.ins().band_imm_s(s[1], LONG_LEN);
        let skip = self.b.ins().ishl_imm_u(cut.a, 3);
        let skip = self.b.ins().band_imm_s(skip, 56);
        let word = self.b.ins().ushr(s[0], skip);
        // Ciò che dalla seconda parola entra nella prima: anche qui due scorrimenti.
        let most = self.int(56);
        let up = self.b.ins().isub(most, skip);
        let carry = self.b.ins().ishl_imm_u(tail, 8);
        let carry = self.b.ins().ishl(carry, up);
        let word = self.b.ins().bor(word, carry);
        let tail = self.b.ins().ushr(tail, skip);
        let past = self.b.ins().band_imm_s(cut.a, 8);
        let word = self.b.ins().select(past, tail, word);
        let tail = self.b.ins().select(past, zero, tail);
        // La maschera degli ultimi `n % 8` byte.
        let bits = self.b.ins().ishl_imm_u(cut.n, 3);
        let one = self.int(1);
        let mask = self.b.ins().ishl(one, bits);
        let mask = self.b.ins().iadd_imm_s(mask, -1);
        let low = self.b.ins().band(word, mask);
        let high = self.b.ins().band(tail, mask);
        [self.if_wide(cut, word, low), self.if_wide(cut, high, zero)]
    }
}
