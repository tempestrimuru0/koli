//! Le stringhe nel codice generato: due parole. L'ultimo byte della seconda è la
//! lunghezza di una corta, fino a 15 byte, che sta nelle parole stesse; 0xFF per una
//! lunga, con la lunghezza nei byte sotto e nella prima parola il puntatore al
//! blocco. La forma è unica: vedi `strings::Str`.

use super::*;

impl Gen<'_, '_> {
    /// Diramazione sul segno della seconda parola: chiude il blocco corrente.
    pub(super) fn by_form(&mut self, s: Text, short: Block, long: Block) {
        let is_long = self.is_long(s);
        self.branch(is_long, long, short);
    }

    pub(super) fn is_long(&mut self, s: Text) -> Value {
        self.b.ins().icmp_imm_s(IntCC::SignedLessThan, s[1], 0)
    }

    /// Chiama `f`, che aggiunge o toglie un riferimento, solo se c'è un blocco.
    pub(super) fn on_block(&mut self, s: Text, f: FuncId) {
        let call = self.b.create_block();
        let done = self.b.create_block();
        self.by_form(s, done, call);
        self.b.switch_to_block(call);
        self.call(f, &s);
        self.jump(done);
        self.b.switch_to_block(done);
    }

    /// Senza leggere la memoria.
    pub(super) fn str_len(&mut self, s: Text) -> Value {
        let is_long = self.is_long(s);
        let short = self.b.ins().ushr_imm_u(s[1], 56);
        let long = self.b.ins().band_imm_s(s[1], LONG_LEN);
        self.b.ins().select(is_long, long, short)
    }

    /// `s[i]`: un confronto senza segno esclude anche gli indici negativi. La forma si
    /// guarda per prima: così LLVM fa di un ciclo una copia per forma, e nella copia
    /// restano solo i conti che servono.
    pub(super) fn str_byte(&mut self, s: Text, i: Value, pos: u32) -> Value {
        let short = self.b.create_block();
        let long = self.b.create_block();
        let done = self.b.create_block();
        let result = self.b.append_block_param(done, types::I64);
        self.by_form(s, short, long);

        self.b.switch_to_block(short);
        let len = self.b.ins().ushr_imm_u(s[1], 56);
        let out = self.b.ins().icmp(IntCC::UnsignedGreaterThanOrEqual, i, len);
        self.trap_if(out, T_INDEX, pos);
        let second = self.b.ins().band_imm_s(i, 8);
        let word = self.b.ins().select(second, s[1], s[0]);
        // Lo scorrimento usa i 6 bit bassi: il posto nella parola.
        let bits = self.b.ins().ishl_imm_u(i, 3);
        let shifted = self.b.ins().ushr(word, bits);
        let byte = self.b.ins().band_imm_s(shifted, 255);
        self.b.ins().jump(done, &[BlockArg::Value(byte)]);

        self.b.switch_to_block(long);
        let len = self.b.ins().band_imm_s(s[1], LONG_LEN);
        let out = self.b.ins().icmp(IntCC::UnsignedGreaterThanOrEqual, i, len);
        self.trap_if(out, T_INDEX, pos);
        let at = self.b.ins().iadd(s[0], i);
        self.tag_text(at);
        let byte = self
            .b
            .ins()
            .load(types::I8, MemFlagsData::trusted(), at, DATA as i32);
        let byte = self.b.ins().uextend(types::I64, byte);
        self.b.ins().jump(done, &[BlockArg::Value(byte)]);
        self.b.switch_to_block(done);
        result
    }

    /// Parole uguali: sì. Seconde parole diverse, cioè lunghezze o forme diverse, o
    /// due corte: no. Fra due lunghe, i primi otto byte e il runtime solo se serve.
    pub(super) fn str_equal(&mut self, a: Text, b: Text) -> Value {
        let differ = self.b.create_block();
        let blocks = self.b.create_block();
        let call = self.b.create_block();
        let done = self.b.create_block();
        let result = self.b.append_block_param(done, types::I8);
        let no = self.b.ins().iconst(types::I8, 0);
        let yes = self.b.ins().iconst(types::I8, 1);
        let words = self.b.ins().bxor(a[0], b[0]);
        let tails = self.b.ins().bxor(a[1], b[1]);
        let unlike = self.b.ins().bor(words, tails);
        self.b
            .ins()
            .brif(unlike, differ, NO_ARGS, done, &[BlockArg::Value(yes)]);
        self.b.switch_to_block(differ);
        let same_len = self.b.ins().icmp_imm_s(IntCC::Equal, tails, 0);
        let is_long = self.is_long(a);
        let maybe = self.b.ins().band(same_len, is_long);
        self.b
            .ins()
            .brif(maybe, blocks, NO_ARGS, done, &[BlockArg::Value(no)]);
        self.b.switch_to_block(blocks);
        let flags = MemFlagsData::trusted();
        self.tag_text(a[0]);
        self.tag_text(b[0]);
        let x = self.b.ins().load(types::I64, flags, a[0], DATA as i32);
        let y = self.b.ins().load(types::I64, flags, b[0], DATA as i32);
        let unlike = self.b.ins().icmp(IntCC::NotEqual, x, y);
        self.b
            .ins()
            .brif(unlike, done, &[BlockArg::Value(no)], call, NO_ARGS);
        self.b.switch_to_block(call);
        let order = self.call(self.rt.str_cmp, &[a[0], a[1], b[0], b[1]])[0];
        let equal = self.b.ins().icmp_imm_s(IntCC::Equal, order, 0);
        self.b.ins().jump(done, &[BlockArg::Value(equal)]);
        self.b.switch_to_block(done);
        result
    }
}
