//! Accodare a una stringa senza chiamare il runtime, nel caso di gran lunga più
//! comune: la stringa è lunga, non è condivisa, nel suo blocco c'è spazio e ciò che
//! si aggiunge è corto. Tutto il resto lo fa il runtime, con lo stesso risultato.

use super::*;

/// Le posizioni nel blocco di una stringa: conteggio, lunghezza e capacità.
const COUNT: i32 = 0;
const LEN: i32 = 8;
const CAPACITY: i32 = 16;

/// Con più pezzi di così si chiama il runtime: il codice in linea crescerebbe.
const MAX_PIECES: usize = 4;

/// `slice(t, a, a + 1)` con `a` una variabile o un letterale.
pub(super) fn one_byte(a: &TExpr, b: &TExpr) -> bool {
    match (&a.kind, &b.kind) {
        (TKind::Int(x), TKind::Int(y)) => x.checked_add(1) == Some(*y),
        (TKind::Var(_), TKind::Chain(first, rest)) => {
            matches!(rest.as_slice(), [(BinOp::Add, _, one)] if matches!(one.kind, TKind::Int(1)))
                && select::same(a, first)
        }
        _ => false,
    }
}

impl Gen<'_, '_> {
    /// Se `s` è lunga, solo di chi la sta allungando e con spazio per altri `room`
    /// byte, prosegue in un blocco nuovo; altrimenti va in `slow`. Ritorna la
    /// lunghezza.
    fn with_room(&mut self, s: Text, room: i64, slow: Block) -> Value {
        let long = self.b.create_block();
        self.by_form(s, slow, long);
        self.b.switch_to_block(long);
        let flags = MemFlagsData::trusted();
        let count = self.b.ins().load(types::I64, flags, s[0], COUNT);
        let capacity = self.b.ins().load(types::I64, flags, s[0], CAPACITY);
        let len = self.b.ins().band_imm_s(s[1], LONG_LEN);
        let after = self.b.ins().iadd_imm_s(len, room);
        let alone = self.b.ins().icmp_imm_s(IntCC::Equal, count, 1);
        let fits = self
            .b
            .ins()
            .icmp(IntCC::SignedLessThanOrEqual, after, capacity);
        let good = self.b.ins().band(alone, fits);
        let fast = self.b.create_block();
        self.branch(good, fast, slow);
        self.b.switch_to_block(fast);
        len
    }

    /// Dove si uniscono la strada in linea e quella del runtime, con la stringa nuova.
    fn joined(&mut self) -> (Block, Vec<Value>) {
        let done = self.b.create_block();
        let new = (0..2)
            .map(|_| self.b.append_block_param(done, types::I64))
            .collect();
        (done, new)
    }

    /// Scrive la lunghezza nuova di `s`, cresciuta di `by`, e va in `done`.
    fn lengthen(&mut self, s: Text, len: Value, by: Value, done: Block) {
        let after = self.b.ins().iadd(len, by);
        self.b
            .ins()
            .store(MemFlagsData::trusted(), after, s[0], LEN);
        // La lunghezza sta nei byte bassi della seconda parola, e lì cresce uguale.
        let tail = self.b.ins().iadd(s[1], by);
        let new = [BlockArg::Value(s[0]), BlockArg::Value(tail)];
        self.b.ins().jump(done, &new);
    }

    /// `s + a + b`, con `s` consumata. `pos` è la posizione del trap della memoria.
    pub(super) fn extended(&mut self, s: Text, pieces: &[Text], pos: u32) -> Vec<Value> {
        let call = |g: &mut Self| {
            let list = g.spill(&pieces.concat());
            let n = g.int(pieces.len() as i64);
            let pos = g.int(i64::from(pos));
            g.call_text(g.rt.append, &[s[0], s[1], list, n, pos])
        };
        if !self.shared.opt || pieces.len() > MAX_PIECES {
            return call(self);
        }
        let slow = self.b.create_block();
        let (done, new) = self.joined();
        // Una stringa corta ha la seconda parola non negativa.
        let mut tails = pieces[0][1];
        for piece in &pieces[1..] {
            tails = self.b.ins().bor(tails, piece[1]);
        }
        let short = self.b.create_block();
        let some_long = self.b.ins().icmp_imm_s(IntCC::SignedLessThan, tails, 0);
        self.branch(some_long, slow, short);
        self.b.switch_to_block(short);
        // Si scrivono sempre le due parole intere, 16 byte: ciò che va oltre il pezzo
        // resta fuori dalla lunghezza, e il pezzo dopo ci scrive sopra.
        let len = self.with_room(s, 16 * pieces.len() as i64, slow);
        let mut by = self.int(0);
        let flags = MemFlagsData::new().with_notrap();
        for piece in pieces {
            let end = self.b.ins().iadd(len, by);
            let at = self.b.ins().iadd(s[0], end);
            for (word, offset) in piece.iter().zip([0, 8]) {
                self.b.ins().store(flags, *word, at, DATA as i32 + offset);
            }
            let bytes = self.b.ins().ushr_imm_u(piece[1], 56);
            by = self.b.ins().iadd(by, bytes);
        }
        self.lengthen(s, len, by, done);
        self.b.switch_to_block(slow);
        let other = call(self);
        let other: Vec<BlockArg> = other.into_iter().map(BlockArg::Value).collect();
        self.b.ins().jump(done, &other);
        self.b.switch_to_block(done);
        new
    }

    /// `s + slice(source, i, i + 1)`, con `s` consumata; `args` sono quelli di
    /// `koli_append_slice`, `pos` la posizione del trap dell'indice.
    pub(super) fn with_byte(
        &mut self,
        source: Text,
        i: Value,
        pos: u32,
        args: &[Value],
    ) -> Vec<Value> {
        let s = [args[0], args[1]];
        let slow = self.b.create_block();
        let (done, new) = self.joined();
        let len = self.with_room(s, 1, slow);
        // Come la fetta: `i` fuori da `0..len(source)` è lo stesso trap.
        let byte = self.str_byte(source, i, pos);
        let byte = self.b.ins().ireduce(types::I8, byte);
        let at = self.b.ins().iadd(s[0], len);
        self.b
            .ins()
            .store(MemFlagsData::trusted(), byte, at, DATA as i32);
        let one = self.int(1);
        self.lengthen(s, len, one, done);
        self.b.switch_to_block(slow);
        let other = self.call_text(self.rt.append_slice, args);
        let other: Vec<BlockArg> = other.into_iter().map(BlockArg::Value).collect();
        self.b.ins().jump(done, &other);
        self.b.switch_to_block(done);
        new
    }
}
