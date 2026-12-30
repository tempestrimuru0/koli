//! `str`: due parole. Fino a 15 byte sono la stringa stessa; oltre, il puntatore a
//! `{conteggio, lunghezza, capacità, byte...}`, con conteggio dei riferimenti
//! atomico, e la lunghezza. I letterali sono immortali.
//! Nessuna di queste funzioni può andare in panic.

use std::io::Read;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};

use crate::float::{self, Text};
use crate::runtime::{self, koli_trap, T_LENGTH, T_SLICE};

/// Il solo conteggio dei valori che non si liberano mai.
pub const IMMORTAL: i64 = i64::MIN;
/// Byte prima dei dati.
pub const DATA: usize = std::mem::size_of::<Block>();

/// Una `str` come sta in variabili, campi ed elementi di array.
///
/// Corta, fino a `SMALL` byte: i byte dal primo di `word` in poi, zeri, e nell'ultimo
/// byte di `tail` la lunghezza. Lunga: `word` è il puntatore al blocco, l'ultimo byte
/// di `tail` è 0xFF e gli altri sette la lunghezza, la stessa che ha il blocco. La
/// forma è unica: due corte uguali hanno le stesse parole, la vuota è due zeri, e una
/// stringa di `SMALL` byte o meno non sta mai in un blocco. Le corte non hanno
/// conteggio.
#[repr(C)]
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Str {
    pub word: i64,
    pub tail: i64,
}

#[repr(C)]
struct Block {
    count: AtomicI64,
    len: i64,
    capacity: i64,
}

/// I byte che stanno nelle parole stesse.
pub const SMALL: usize = 15;

/// Il segno di una stringa lunga: `tail` è negativa solo per loro.
const LONG: i64 = 0xFF << 56;

/// I bit di `tail` con la lunghezza di una stringa lunga.
pub const LONG_LEN: i64 = !LONG;

/// La seconda parola di una stringa di `len` byte che sta in un blocco.
pub fn long_tail(len: usize) -> i64 {
    LONG | len as i64
}

impl Str {
    pub fn is_small(self) -> bool {
        self.tail >= 0
    }

    fn len(self) -> usize {
        if self.is_small() {
            (self.tail >> 56) as usize
        } else {
            (self.tail & LONG_LEN) as usize
        }
    }

    /// Vero se il blocco di una lunga ha un conteggio valido e la lunghezza che dice
    /// la seconda parola.
    ///
    /// # Safety
    /// `self` è una stringa lunga viva, o in quarantena.
    unsafe fn intact(self) -> bool {
        let block = self.block();
        valid((*block).count.load(Ordering::Relaxed)) && (*block).len as usize == self.len()
    }

    /// Una stringa corta senza gli spazi in testa e in coda; `blanks` dà un bit per ogni
    /// spazio. `None` se è lunga.
    pub fn trimmed(self, blanks: impl Fn(&[u8; 16]) -> u32) -> Option<Str> {
        if !self.is_small() {
            return None;
        }
        let all = self.words();
        let kept = !blanks(&all) & ((1 << self.len()) - 1);
        if kept == 0 {
            return Some(Str { word: 0, tail: 0 });
        }
        let from = kept.trailing_zeros();
        let len = 32 - kept.leading_zeros() - from;
        let all = u128::from_le_bytes(all) >> (8 * from) & !(u128::MAX << (8 * len))
            | (len as u128) << 120;
        Some(Str {
            word: all as i64,
            tail: (all >> 64) as i64,
        })
    }

    /// La stringa corta dei primi `len` byte di `text`, dal più basso; gli altri sono zeri.
    fn short(text: u128, len: usize) -> Str {
        let all = text | (len as u128) << 120;
        Str {
            word: all as i64,
            tail: (all >> 64) as i64,
        }
    }

    /// Le due parole come byte: di una stringa corta, il testo e poi zeri.
    pub fn words(self) -> [u8; 16] {
        (self.word as u64 as u128 | (self.tail as u64 as u128) << 64).to_le_bytes()
    }

    fn block(self) -> *mut Block {
        self.word as usize as *mut Block
    }

    /// La stringa che sta in un blocco, con la lunghezza che il blocco ha ora.
    ///
    /// # Safety
    /// `block` è un blocco vivo con più di `SMALL` byte.
    unsafe fn long(block: *mut Block) -> Str {
        Str {
            word: block as usize as i64,
            tail: long_tail((*block).len as usize),
        }
    }
}

/// La stringa di al più `SMALL` byte.
pub fn small(bytes: &[u8]) -> Str {
    pack(&[bytes])
}

/// Parti che insieme non superano `SMALL` byte.
fn pack(parts: &[&[u8]]) -> Str {
    let mut all = [0u8; 16];
    let mut len = 0;
    for part in parts {
        all[len..len + part.len()].copy_from_slice(part);
        len += part.len();
    }
    all[SMALL] = len as u8;
    let all = u128::from_le_bytes(all);
    Str {
        word: all as i64,
        tail: (all >> 64) as i64,
    }
}

/// Blocco di un letterale, di proprietà di chi compila: vive quanto il codice.
pub fn literal(bytes: &[u8]) -> Box<[u64]> {
    let mut block = vec![0u64; (DATA + bytes.len()).div_ceil(8)].into_boxed_slice();
    block[0] = IMMORTAL as u64;
    block[1] = bytes.len() as u64;
    block[2] = bytes.len() as u64;
    // SAFETY: il blocco ha almeno `DATA + bytes.len()` byte.
    unsafe {
        let data = block.as_mut_ptr().cast::<u8>().add(DATA);
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), data, bytes.len());
    }
    block
}

/// Un conteggio valido è quello immortale o almeno uno; il byte con cui si
/// sporcano i blocchi liberati non dà né l'uno né l'altro.
fn valid(count: i64) -> bool {
    count == IMMORTAL || (1..1 << 62).contains(&count)
}

/// Aggiunge `by` riferimenti. `false` se il blocco non è valido.
///
/// # Safety
/// `s` è una stringa viva, o in quarantena.
pub unsafe fn try_retain(s: Str, by: i64) -> bool {
    if s.is_small() {
        return true;
    }
    let block = s.block();
    if runtime::checking() && !s.intact() {
        return false;
    }
    let count = (*block).count.load(Ordering::Relaxed);
    if count != IMMORTAL {
        (*block).count.fetch_add(by, Ordering::Relaxed);
    }
    true
}

/// Toglie un riferimento e libera il blocco con l'ultimo. `false` se non è valido.
///
/// # Safety
/// Come `try_retain`; il chiamante possiede il riferimento che cede.
pub unsafe fn try_release(s: Str) -> bool {
    if s.is_small() {
        return true;
    }
    let block = s.block();
    if runtime::checking() && !s.intact() {
        return false;
    }
    // Con un solo proprietario nessun altro può toccare il conteggio: niente
    // sottrazione atomica. `Acquire` vede le scritture di chi ha lasciato prima.
    let count = (*block).count.load(Ordering::Acquire);
    if count == IMMORTAL || (count != 1 && (*block).count.fetch_sub(1, Ordering::AcqRel) != 1) {
        return true;
    }
    let capacity = (*block).capacity;
    runtime::free_counted(block.cast(), capacity as usize + DATA);
    true
}

/// Riscrive `part` nel blocco di `s`, se il blocco è solo suo e ci sta: la capacità
/// resta. Non in modalità di verifica, né per una `part` che sta nelle parole.
///
/// # Safety
/// `s` è posseduta dal chiamante e `part` non sta nel suo blocco.
pub unsafe fn try_rewrite(s: &mut Str, part: &[u8]) -> bool {
    if s.is_small() || part.len() <= SMALL || runtime::checking() {
        return false;
    }
    let block = s.block();
    // Uno esclude anche i letterali. `Acquire` come in `try_release`.
    if (*block).count.load(Ordering::Acquire) != 1 {
        return false;
    }
    // Un blocco molto più grande del pezzo si lascia: chi tiene il pezzo terrebbe
    // tutta la capacità.
    let capacity = (*block).capacity as usize;
    if part.len() > capacity || part.len() < capacity / 4 {
        return false;
    }
    (*block).len = 0;
    append_part(block, part);
    *s = Str::long(block);
    true
}

/// I byte di una stringa. Quelli di una stringa corta stanno nelle parole stesse:
/// per questo si passa un riferimento, e il risultato vive quanto lei.
///
/// # Safety
/// `*s` è una stringa viva.
pub unsafe fn bytes(s: &Str) -> &[u8] {
    let data = if s.is_small() {
        // Le parole sono memorizzate con il byte meno significativo per primo.
        (s as *const Str).cast::<u8>()
    } else {
        if runtime::checking() && !s.intact() {
            runtime::corrupted();
        }
        s.block().cast::<u8>().add(DATA)
    };
    std::slice::from_raw_parts(data, s.len())
}

/// Blocco nuovo con conteggio uno, lunghezza zero e spazio per `capacity` byte.
fn new_block(capacity: usize, pos: i64) -> *mut Block {
    let Some(size) = capacity.checked_add(DATA) else {
        koli_trap(T_LENGTH, pos)
    };
    let p = runtime::alloc_counted(size, pos).cast::<Block>();
    // SAFETY: il blocco è nuovo e grande almeno quanto l'intestazione.
    unsafe {
        p.write(Block {
            count: AtomicI64::new(1),
            len: 0,
            capacity: capacity as i64,
        });
    }
    p
}

/// Una stringa che si sta scrivendo, già nel blocco dove resterà.
pub struct Building {
    block: *mut Block,
}

impl Building {
    /// Vuota, con posto per `capacity` byte; `None` se la memoria è finita.
    pub fn new(capacity: usize) -> Option<Building> {
        if capacity > MAX_LEN {
            return None;
        }
        let block = runtime::try_alloc(DATA + capacity).cast::<Block>();
        if block.is_null() {
            return None;
        }
        // SAFETY: il blocco è nuovo e grande almeno quanto l'intestazione.
        unsafe {
            block.write(Block {
                count: AtomicI64::new(1),
                len: 0,
                capacity: capacity as i64,
            });
        }
        Some(Building { block })
    }

    fn sizes(&self) -> (usize, usize) {
        // SAFETY: il blocco è vivo quanto `self`.
        unsafe { ((*self.block).len as usize, (*self.block).capacity as usize) }
    }

    /// Fa posto per altri `more` byte. Falso, e niente è cambiato, se la memoria è finita.
    pub fn reserve(&mut self, more: usize) -> bool {
        let (len, capacity) = self.sizes();
        if more <= capacity - len {
            return true;
        }
        let wanted = len.saturating_add(more).max(capacity.saturating_mul(2));
        let Some(larger) = Building::new(wanted) else {
            return false;
        };
        // SAFETY: il blocco nuovo ha posto per tutto il vecchio.
        unsafe { append_part(larger.block, self.written()) };
        *self = larger;
        true
    }

    pub fn written(&self) -> &[u8] {
        // SAFETY: i primi `len` byte dopo l'intestazione sono scritti.
        unsafe {
            std::slice::from_raw_parts(
                self.block.cast::<u8>().add(DATA),
                (*self.block).len as usize,
            )
        }
    }

    /// Accoda `part`; se lo spazio non è stato chiesto prima, la parte si perde.
    #[inline]
    pub fn put(&mut self, part: &[u8]) {
        let (len, capacity) = self.sizes();
        debug_assert!(part.len() <= capacity - len);
        if part.len() <= capacity - len {
            // SAFETY: c'è posto, e `part` non sta nella parte ancora da scrivere.
            unsafe { append_part(self.block, part) };
        }
    }

    /// Come `put`, di `f` di ogni byte di `part`.
    pub fn put_each(&mut self, part: &[u8], f: impl Fn(u8) -> u8) {
        let (len, capacity) = self.sizes();
        debug_assert!(part.len() <= capacity - len);
        if part.len() <= capacity - len {
            // SAFETY: c'è posto, e `part` non sta nella parte ancora da scrivere.
            unsafe {
                let to = self.block.cast::<u8>().add(DATA + len);
                for (i, &b) in part.iter().enumerate() {
                    to.add(i).write(f(b));
                }
                (*self.block).len += part.len() as i64;
            }
        }
    }

    /// La stringa finita. Nelle parole se è corta, e in un blocco della sua misura se in
    /// questo resterebbe vuoto più di metà.
    pub fn done(self, pos: i64) -> Str {
        let (len, capacity) = self.sizes();
        if len <= SMALL || len < capacity / 2 {
            return from_parts(&[self.written()], pos);
        }
        runtime::adopt();
        // SAFETY: il blocco ha più di `SMALL` byte, e passa alla stringa.
        unsafe { Str::long(std::mem::ManuallyDrop::new(self).block) }
    }
}

impl Drop for Building {
    fn drop(&mut self) {
        let capacity = self.sizes().1;
        // SAFETY: il blocco viene da `new`, e `done` non lo ha ceduto.
        unsafe { runtime::unalloc(self.block.cast(), DATA + capacity) };
    }
}

/// # Safety
/// `s` ha capacità per `part` oltre la lunghezza attuale, e `part` non si
/// sovrappone alla zona scritta.
unsafe fn append_part(s: *mut Block, part: &[u8]) {
    let end = s.cast::<u8>().add(DATA + (*s).len as usize);
    // Il caso di gran lunga più comune, senza chiamare `memcpy`.
    if part.len() == 1 {
        *end = part[0];
    } else {
        std::ptr::copy_nonoverlapping(part.as_ptr(), end, part.len());
    }
    (*s).len += part.len() as i64;
}

/// Stringa con i byte dati: nelle parole se sono pochi, altrimenti in un blocco.
pub fn from_parts(parts: &[&[u8]], pos: i64) -> Str {
    let total = total_len(parts.iter().copied(), pos);
    if total <= SMALL {
        return pack(parts);
    }
    let block = new_block(total, pos);
    // SAFETY: il blocco è nuovo e della misura giusta.
    unsafe {
        for part in parts {
            append_part(block, part);
        }
        Str::long(block)
    }
}

/// La stringa dei byte `all[from..to]`, con `from <= to <= all.len()`. Di una corta,
/// se il testo ne ha almeno 16, bastano una lettura di 16 byte e una maschera.
pub fn piece(all: &[u8], from: usize, to: usize, pos: i64) -> Str {
    let len = to - from;
    if len <= SMALL {
        // In fondo al testo si leggono i suoi ultimi 16 byte, e si tolgono quelli prima.
        let room = match (all[from..].first_chunk::<16>(), all.last_chunk::<16>()) {
            (Some(room), _) => Some(u128::from_le_bytes(*room)),
            (None, Some(_)) if from == all.len() => Some(0),
            (None, Some(room)) => Some(u128::from_le_bytes(*room) >> (8 * (from + 16 - all.len()))),
            (None, None) => None,
        };
        if let Some(room) = room {
            let kept = room & !(u128::MAX << (8 * len));
            return Str::short(kept, len);
        }
    }
    from_parts(&[&all[from..to]], pos)
}

/// Le stringhe di `items` in fila, con `sep` fra l'una e l'altra: una sola allocazione
/// e una sola copia.
///
/// # Safety
/// Ogni stringa di `items` è viva.
pub unsafe fn joined(items: &[Str], sep: &[u8], pos: i64) -> Str {
    let mut total = 0usize;
    for (i, item) in items.iter().enumerate() {
        let more = bytes(item).len() + if i > 0 { sep.len() } else { 0 };
        total = match total.checked_add(more) {
            Some(t) if t <= MAX_LEN => t,
            _ => koli_trap(T_LENGTH, pos),
        };
    }
    if total <= SMALL {
        let parts = items.iter().enumerate().flat_map(|(i, item)| {
            let before: &[u8] = if i > 0 { sep } else { b"" };
            [before, bytes(item)]
        });
        let mut word = [0u8; SMALL];
        let mut len = 0;
        for part in parts {
            word[len..len + part.len()].copy_from_slice(part);
            len += part.len();
        }
        return small(&word[..len]);
    }
    let block = new_block(total, pos);
    for (i, item) in items.iter().enumerate() {
        if i > 0 {
            append_part(block, sep);
        }
        let len = (*block).len as usize;
        if item.is_small() && total - len >= 16 {
            // Le due parole insieme: i byte di troppo li copre ciò che segue, che c'è
            // sempre, perché una stringa corta ne ha al più 15.
            let end = block.cast::<u8>().add(DATA + len);
            end.cast::<Str>().write_unaligned(*item);
            (*block).len += item.len() as i64;
        } else {
            append_part(block, bytes(item));
        }
    }
    Str::long(block)
}

/// Una lunghezza sta nei sette byte bassi di `tail`; la memoria finisce molto prima.
const MAX_LEN: usize = 1 << 55;

fn total_len<'a>(parts: impl Iterator<Item = &'a [u8]>, pos: i64) -> usize {
    let mut total = 0usize;
    for p in parts {
        total = match total.checked_add(p.len()) {
            Some(t) if t <= MAX_LEN => t,
            _ => koli_trap(T_LENGTH, pos),
        };
    }
    total
}

/// I byte degli `n` operandi in `list`.
///
/// # Safety
/// `list` ha `n` stringhe vive.
unsafe fn operands<'a>(list: *const Str, n: i64) -> Vec<&'a [u8]> {
    std::slice::from_raw_parts(list, n as usize)
        .iter()
        .map(|s| bytes(s))
        .collect()
}

// Dal codice generato una `str` arriva come due parole, e una che si rende si
// scrive in `out`, l'ultimo parametro.

pub extern "C" fn koli_retain(word: i64, tail: i64) {
    // SAFETY: il codice generato passa solo stringhe che possiede o ha in prestito.
    if !unsafe { try_retain(Str { word, tail }, 1) } {
        runtime::corrupted();
    }
}

pub extern "C" fn koli_release(word: i64, tail: i64) {
    // SAFETY: come sopra; il riferimento ceduto è del chiamante.
    if !unsafe { try_release(Str { word, tail }) } {
        runtime::corrupted();
    }
}

/// `a + b + c`: una sola allocazione.
///
/// # Safety
/// `list` ha `n` stringhe vive, `out` è scrivibile.
pub unsafe extern "C" fn koli_concat(list: *const Str, n: i64, pos: i64, out: *mut Str) {
    out.write(from_parts(&operands(list, n), pos));
}

/// Accoda `parts` a `s`, di cui consuma il riferimento e ritorna quello nuovo. Sul
/// posto se `s` non è condivisa e c'è spazio, altrimenti copia raddoppiando.
///
/// # Safety
/// `s` è posseduta dal chiamante, `own` sono i suoi byte di partenza. Le parti
/// possono stare dentro `s`, fra quei byte.
unsafe fn extend<'a>(
    s: Str,
    own: &'a [u8],
    parts: impl Iterator<Item = &'a [u8]> + Clone,
    pos: i64,
) -> Str {
    let total = total_len(std::iter::once(own).chain(parts.clone()), pos);
    if total <= SMALL {
        // Allora anche `s` è corta: non c'è niente da rilasciare.
        let mut word = [0u8; SMALL];
        let mut len = 0;
        for part in std::iter::once(own).chain(parts) {
            word[len..len + part.len()].copy_from_slice(part);
            len += part.len();
        }
        return small(&word[..len]);
    }
    let block = s.block();
    if !s.is_small()
        && (*block).count.load(Ordering::Acquire) == 1
        && total <= (*block).capacity as usize
    {
        // I byte già scritti non cambiano: le parti che li leggono restano valide.
        for part in parts {
            append_part(block, part);
        }
        return Str::long(block);
    }
    let capacity = total.max(own.len().saturating_mul(2));
    let larger = new_block(capacity, pos);
    append_part(larger, own);
    for part in parts {
        append_part(larger, part);
    }
    // Il blocco vecchio si rilascia solo ora: una parte può stare lì.
    koli_release(s.word, s.tail);
    Str::long(larger)
}

/// `s = s + a + b`. Un operando può essere `s`: di lui vale la lunghezza di
/// partenza, letta prima di scrivere. Non si alloca nessuna lista.
///
/// # Safety
/// `s` è posseduta dal chiamante, `list` ha `n` stringhe vive, `out` è scrivibile.
pub unsafe extern "C" fn koli_append(
    word: i64,
    tail: i64,
    list: *const Str,
    n: i64,
    pos: i64,
    out: *mut Str,
) {
    let s = Str { word, tail };
    let own = bytes(&s);
    let operands = std::slice::from_raw_parts(list, n as usize);
    let parts = operands
        .iter()
        .map(move |p| if *p == s { own } else { bytes(p) });
    out.write(extend(s, own, parts, pos));
}

/// `s = s + slice(source, a, b)` senza creare la fetta. `pos` ha nella metà bassa
/// la posizione del trap dell'indice e in quella alta quella della memoria.
///
/// # Safety
/// Come `koli_append`; `source` è una stringa viva, anche `s` stessa.
#[allow(clippy::too_many_arguments)]
pub unsafe extern "C" fn koli_append_slice(
    word: i64,
    tail: i64,
    source_word: i64,
    source_tail: i64,
    a: i64,
    b: i64,
    pos: i64,
    out: *mut Str,
) {
    let s = Str { word, tail };
    let source = Str {
        word: source_word,
        tail: source_tail,
    };
    let part = cut(bytes(&source), a, b, pos & 0xffff_ffff);
    out.write(extend(s, bytes(&s), std::iter::once(part), pos >> 32));
}

/// `all[a..b]`, o il trap.
fn cut(all: &[u8], a: i64, b: i64, pos: i64) -> &[u8] {
    match (usize::try_from(a), usize::try_from(b)) {
        (Ok(a), Ok(b)) if a <= b && b <= all.len() => &all[a..b],
        _ => koli_trap(T_SLICE, pos),
    }
}

/// # Safety
/// Le parole sono di due stringhe vive.
pub unsafe extern "C" fn koli_str_cmp(word: i64, tail: i64, word_b: i64, tail_b: i64) -> i64 {
    let b = Str {
        word: word_b,
        tail: tail_b,
    };
    bytes(&Str { word, tail }).cmp(bytes(&b)) as i64
}

/// Il prodotto intero, con la metà alta mescolata nella bassa.
fn fold(a: u64, b: u64) -> u64 {
    let all = u128::from(a) * u128::from(b);
    all as u64 ^ (all >> 64) as u64
}

/// L'impronta di una chiave di `map`, sedici byte alla volta. Ogni parola del testo si
/// mescola con un valore che dipende dal seme: chi sceglie le chiavi non può sapere
/// quali finiscono insieme, né annullare un prodotto.
///
/// # Safety
/// Le parole sono di una stringa viva.
pub unsafe extern "C" fn koli_hash(word: i64, tail: i64, seed: i64) -> i64 {
    // Numeri dispari presi dalle cifre di pi greco.
    const A: u64 = 0x243f_6a88_85a3_08d3;
    const B: u64 = 0x1319_8a2e_0370_7345;
    let first = seed as u64;
    let second = fold(first ^ A, B);
    let s = Str { word, tail };
    let mut h = first;
    if !s.is_small() {
        h = h.wrapping_add((s.len() as u64).wrapping_mul(A));
    }
    let mut take = |a: u64, b: u64| h = fold(a ^ second, b ^ h);
    if s.is_small() {
        // Nella seconda parola c'è anche la lunghezza.
        take(word as u64, tail as u64);
    } else {
        let all = bytes(&s);
        let mut pair = |p: &[u8; 16]| {
            let p = u128::from_le_bytes(*p);
            take(p as u64, (p >> 64) as u64);
        };
        let (chunks, rest) = all.as_chunks::<16>();
        chunks.iter().for_each(&mut pair);
        if let (false, Some(last)) = (rest.is_empty(), all.last_chunk()) {
            pair(last);
        }
    }
    fold(h ^ second, A) as i64
}

/// # Safety
/// Le parole sono di una stringa viva, `out` è scrivibile.
pub unsafe extern "C" fn koli_slice(word: i64, tail: i64, a: i64, b: i64, pos: i64, out: *mut Str) {
    let s = Str { word, tail };
    let all = bytes(&s);
    let len = cut(all, a, b, pos).len();
    out.write(piece(all, a as usize, a as usize + len, pos));
}

/// # Safety
/// `out` è scrivibile.
pub unsafe extern "C" fn koli_to_str_i64(v: i64, pos: i64, out: *mut Str) {
    if let Some((text, len)) = runtime::short_decimal(v) {
        if len <= SMALL {
            return out.write(Str::short(text, len));
        }
    }
    out.write(from_parts(&[runtime::decimal(v, &mut [0; 20])], pos));
}

/// # Safety
/// `out` è scrivibile.
pub unsafe extern "C" fn koli_to_str_f64(v: f64, pos: i64, out: *mut Str) {
    out.write(match float::shortest(v, &mut [0; float::ROOM]) {
        Text::Short(text, len) if len <= SMALL => Str::short(text, len),
        text => from_parts(&[text.bytes(&mut [0; 16])], pos),
    });
}

/// # Safety
/// `out` è scrivibile.
pub unsafe extern "C" fn koli_to_str_bool(v: i64, pos: i64, out: *mut Str) {
    out.write(from_parts(&[(v != 0).to_string().as_bytes()], pos));
}

/// Il numero di otto cifre, un byte l'una, la prima nel più basso: le unisce a coppie, poi
/// a quattro, poi tutte.
fn eight(digits: u64) -> u64 {
    let twos = (digits * 10 + (digits >> 8)) & 0x00ff_00ff_00ff_00ff;
    let fours = (twos * 100 + (twos >> 16)) & 0x0000_ffff_0000_ffff;
    (fours * 10_000 + (fours >> 32)) & 0xffff_ffff
}

impl Str {
    /// Di una stringa corta il testo, quanti byte ha, e se comincia con `-`, che si toglie.
    fn unsigned(self) -> (u128, usize, bool) {
        let all = u128::from_le_bytes(self.words()) & !(0xff << 120);
        if all as u8 == b'-' {
            (all >> 8, self.len() - 1, true)
        } else {
            (all, self.len(), false)
        }
    }

    /// Come `parse_i64` di una stringa corta, con tutte le cifre insieme.
    fn whole_number(self) -> Option<i64> {
        let (text, len, negative) = self.unsigned();
        let v = number(text, len)? as i64;
        Some(if negative { -v } else { v })
    }

    /// Come `parse_f64`; `None` dice solo che serve la strada lunga.
    fn real_number(self) -> Option<f64> {
        /// Potenze di dieci esatte.
        const POWERS: [f64; 16] = [
            1e0, 1e1, 1e2, 1e3, 1e4, 1e5, 1e6, 1e7, 1e8, 1e9, 1e10, 1e11, 1e12, 1e13, 1e14, 1e15,
        ];
        if !self.is_small() {
            return None;
        }
        let (mut text, mut len, negative) = self.unsigned();
        let mut fraction = 0;
        // Il bit alto del primo byte uguale a `.`; quelli dopo possono sbagliare.
        let other = text ^ each(b'.');
        let points = other.wrapping_sub(each(1)) & !other & each(0x80);
        if points != 0 {
            let at = points.trailing_zeros() as usize / 8;
            if at == 0 || at + 1 >= len {
                return None;
            }
            // Si toglie il punto; un altro non è una cifra.
            let before = (1 << (8 * at)) - 1;
            text = text & before | text >> 8 & !before;
            fraction = len - 1 - at;
            len -= 1;
        }
        // Meno di 2^53, quindi esatto: arrotonda solo la divisione.
        let v = number(text, len)? as f64 / POWERS.get(fraction)?;
        Some(if negative { -v } else { v })
    }
}

/// Lo stesso byte in ogni posto.
const fn each(b: u8) -> u128 {
    u128::from_ne_bytes([b; 16])
}

/// Il numero scritto nei primi `len` byte di `text`, al più 15, e poi zeri; `None` se non
/// sono tutte cifre, o non ce n'è.
fn number(text: u128, len: usize) -> Option<u64> {
    if len == 0 {
        return None;
    }
    // L'ultima cifra nel byte più alto; prima della prima, zeri.
    let shift = 8 * (16 - len as u32);
    let digits = (text << shift) ^ (each(b'0') << shift);
    // Un byte sopra 9 arriva al bit alto, da solo o con la somma.
    if (digits.wrapping_add(each(0x76)) | digits) & each(0x80) != 0 {
        return None;
    }
    Some(eight(digits as u64) * 100_000_000 + eight((digits >> 64) as u64))
}

/// Cifre con `_` solo tra due cifre; ritorna il resto.
fn digits(s: &[u8]) -> Option<&[u8]> {
    if !s.first()?.is_ascii_digit() {
        return None;
    }
    let mut i = 1;
    while i < s.len()
        && (s[i].is_ascii_digit() || (s[i] == b'_' && s.get(i + 1).is_some_and(u8::is_ascii_digit)))
    {
        i += 1;
    }
    Some(&s[i..])
}

/// Intero decimale con `-` facoltativo, nell'intervallo di `i64`.
pub fn parse_i64(s: &[u8]) -> Option<i64> {
    let (negative, digits) = match s {
        [b'-', rest @ ..] => (true, rest),
        _ => (false, s),
    };
    if digits.is_empty() {
        return None;
    }
    // Fino a 18 cifre non può esserci overflow.
    if digits.len() <= 18 {
        let mut v = 0;
        for &c in digits {
            let digit = c.wrapping_sub(b'0');
            if digit > 9 {
                return None;
            }
            v = v * 10 + i64::from(digit);
        }
        return Some(if negative { -v } else { v });
    }
    // Un passo solo, con i negativi: `i64::MIN` ci sta.
    let mut v = 0i64;
    for &c in digits {
        let digit = c.wrapping_sub(b'0');
        if digit > 9 {
            return None;
        }
        v = v.checked_mul(10)?.checked_sub(i64::from(digit))?;
    }
    if negative {
        Some(v)
    } else {
        v.checked_neg()
    }
}

/// `cifre` o `cifre.cifre`, con `-` facoltativo, quando il conto è esatto: le cifre
/// fanno un intero fino a 2^53, e una sola divisione per una potenza di dieci esatta
/// arrotonda una volta sola. `None` dice solo che serve la strada lunga.
fn short_f64(s: &[u8]) -> Option<f64> {
    const POWERS: [f64; 16] = [
        1e0, 1e1, 1e2, 1e3, 1e4, 1e5, 1e6, 1e7, 1e8, 1e9, 1e10, 1e11, 1e12, 1e13, 1e14, 1e15,
    ];
    let unsigned = s.strip_prefix(b"-").unwrap_or(s);
    // Al più 16 caratteri: l'intero sta in 64 bit e l'esponente nella tabella.
    if unsigned.len() > 16 {
        return None;
    }
    let (mut whole, mut point) = (0u64, None);
    for (i, &c) in unsigned.iter().enumerate() {
        let digit = c.wrapping_sub(b'0');
        if digit <= 9 {
            whole = whole * 10 + u64::from(digit);
        } else if c == b'.' && point.is_none() && i > 0 {
            point = Some(i);
        } else {
            return None;
        }
    }
    let fraction = point.map_or(0, |i| unsigned.len() - 1 - i);
    if unsigned.is_empty() || (point.is_some() && fraction == 0) || whole > 1 << 53 {
        return None;
    }
    let v = whole as f64 / POWERS.get(fraction)?;
    Some(if s.len() > unsigned.len() { -v } else { v })
}

/// Ciò che produce `to_str` di un numero, e i letterali koli con `-` facoltativo.
pub fn parse_f64(s: &[u8]) -> Option<f64> {
    if let Some(v) = short_f64(s) {
        return Some(v);
    }
    let unsigned = s.strip_prefix(b"-").unwrap_or(s);
    let infinite = unsigned == b"inf";
    if !infinite && unsigned != b"NaN" {
        let mut rest = digits(unsigned)?;
        if let Some(fraction) = rest.strip_prefix(b".") {
            rest = digits(fraction)?;
        }
        if let [b'e' | b'E', exponent @ ..] = rest {
            let exponent = match exponent {
                [b'+' | b'-', digits @ ..] => digits,
                _ => exponent,
            };
            if exponent.is_empty() || !exponent.iter().all(u8::is_ascii_digit) {
                return None;
            }
            rest = b"";
        }
        if !rest.is_empty() {
            return None;
        }
    }
    let text = std::str::from_utf8(s).ok()?;
    // La copia senza `_` serve solo se ce n'è uno.
    let v: f64 = if s.contains(&b'_') {
        text.replace('_', "").parse().ok()?
    } else {
        text.parse().ok()?
    };
    // Un numero finito fuori intervallo non diventa infinito.
    (infinite || !v.is_infinite()).then_some(v)
}

/// # Safety
/// Le parole sono di una stringa viva.
pub unsafe extern "C" fn koli_parse_i64(word: i64, tail: i64, other: i64) -> i64 {
    let s = Str { word, tail };
    if s.is_small() {
        return s.whole_number().unwrap_or(other);
    }
    parse_i64(bytes(&s)).unwrap_or(other)
}

/// # Safety
/// Le parole sono di una stringa viva.
pub unsafe extern "C" fn koli_parse_f64(word: i64, tail: i64, other: f64) -> f64 {
    let s = Str { word, tail };
    if let Some(v) = s.real_number() {
        return v;
    }
    parse_f64(bytes(&s)).unwrap_or(other)
}

/// Quanti byte ha lo standard input se è un file, altrimenti zero: è solo una stima.
fn input_size() -> usize {
    #[cfg(unix)]
    let file = {
        use std::os::fd::AsFd;
        std::io::stdin().as_fd().try_clone_to_owned()
    };
    #[cfg(windows)]
    let file = {
        use std::os::windows::io::AsHandle;
        std::io::stdin().as_handle().try_clone_to_owned()
    };
    #[cfg(not(any(unix, windows)))]
    let file: std::io::Result<std::fs::File> = Err(std::io::ErrorKind::Unsupported.into());
    file.ok()
        .and_then(|f| std::fs::File::from(f).metadata().ok())
        .filter(std::fs::Metadata::is_file)
        // Un file enorme letto solo in parte non deve chiedere tutta la memoria.
        .map_or(0, |m| m.len().min(1 << 30) as usize)
}

/// Tutto lo standard input la prima volta, poi la stringa vuota.
///
/// # Safety
/// `out` è scrivibile.
pub unsafe extern "C" fn koli_read_input(pos: i64, out: *mut Str) {
    static READ: AtomicBool = AtomicBool::new(false);
    // Chi scrive l'input può aspettare ciò che il programma ha già stampato.
    runtime::flush();
    if READ.swap(true, Ordering::Relaxed) {
        out.write(from_parts(&[], pos));
        return;
    }
    let mut stdin = std::io::stdin().lock();
    // Direttamente nel blocco della stringa. Di un file si sa quanto è grande, e il byte
    // in più fa trovare la fine senza crescere.
    let before = crate::native::leftover();
    let size = input_size().saturating_add(1).max(4096);
    let mut block = new_block(size.max(before.len()), pos);
    append_part(block, &before);
    loop {
        let (len, capacity) = ((*block).len as usize, (*block).capacity as usize);
        if len == capacity {
            let larger = new_block(capacity.saturating_mul(2), pos);
            append_part(larger, bytes(&Str::long(block)));
            koli_release(block as usize as i64, long_tail(len));
            block = larger;
            continue;
        }
        let data = block.cast::<u8>().add(DATA + len);
        // `Read` vuole byte già scritti: si azzera poco per volta.
        let room = (capacity - len).min(1 << 16);
        data.write_bytes(0, room);
        match stdin.read(std::slice::from_raw_parts_mut(data, room)) {
            Ok(0) => break,
            Ok(n) => (*block).len += n as i64,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => {
                (*block).len = 0;
                break;
            }
        }
    }
    let len = (*block).len as usize;
    let whole = Str::long(block);
    // Una stringa corta non sta in un blocco, e uno troppo grande si rende.
    if len <= SMALL || len < (*block).capacity as usize / 2 {
        out.write(from_parts(&[bytes(&whole)], pos));
        koli_release(whole.word, whole.tail);
    } else {
        out.write(whole);
    }
}

/// I byte così come sono, più a capo. Un terminale Windows rifiuta i byte non
/// UTF-8: solo lì si sostituiscono, per non perdere la riga.
///
/// # Safety
/// Le parole sono di una stringa viva.
pub unsafe extern "C" fn koli_print_str(word: i64, tail: i64) {
    runtime::print_line(bytes(&Str { word, tail }));
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Più lunga di `SMALL`, quindi in un blocco.
    const LONG: &[u8] = b"ciao mondo lungo";

    #[test]
    fn double_free_and_use_after_free_are_caught() {
        runtime::set_check_memory();
        let s = from_parts(&[LONG], 0);
        assert!(!s.is_small());
        // SAFETY: i blocchi liberati restano in quarantena, quindi leggibili.
        unsafe {
            assert!(try_retain(s, 1));
            assert!(try_release(s));
            assert!(try_release(s), "l'ultimo riferimento");
            assert!(!try_release(s), "doppia liberazione");
            assert!(!try_retain(s, 1), "uso dopo la liberazione");
        }
    }

    #[test]
    fn a_wrong_length_is_caught() {
        runtime::set_check_memory();
        let s = from_parts(&[LONG], 0);
        for by in [-1, 1] {
            let wrong = Str {
                tail: s.tail + by,
                ..s
            };
            // SAFETY: il blocco è vivo.
            unsafe {
                assert!(!try_retain(wrong, 1), "{by}");
                assert!(!try_release(wrong), "{by}");
            }
        }
        // SAFETY: il riferimento è del test.
        assert!(unsafe { try_release(s) });
        assert_eq!((small(b"").word, small(b"").tail), (0, 0));
    }

    #[test]
    fn literals_are_never_freed() {
        runtime::set_check_memory();
        let block = literal(LONG);
        let s = Str {
            word: block.as_ptr() as i64,
            tail: long_tail(LONG.len()),
        };
        // SAFETY: il blocco vive per tutto il test.
        unsafe {
            for _ in 0..3 {
                assert!(try_release(s));
            }
            assert_eq!(bytes(&s), LONG);
        }
    }

    #[test]
    fn short_strings_have_one_form_and_no_block() {
        runtime::set_check_memory();
        let all = b"\x00\xff2345678901234567";
        for len in 0..all.len() {
            let s = from_parts(&[&all[..len]], 0);
            assert_eq!(s.is_small(), len <= SMALL, "{len}");
            // SAFETY: stringa viva, di cui il test possiede l'unico riferimento.
            unsafe {
                assert_eq!(bytes(&s), &all[..len]);
                if len <= SMALL {
                    assert_eq!(s, small(&all[..len]));
                    // Senza conteggio: toglierne di più non fa danni.
                    assert!(try_release(s) && try_release(s));
                } else {
                    assert!(try_release(s));
                }
            }
        }
    }

    #[test]
    fn appending_keeps_the_form_unique() {
        runtime::set_check_memory();
        let ab = from_parts(&[b"ab"], 0);
        // SAFETY: stringhe vive; `s` è posseduta e ceduta a ogni accodamento.
        unsafe {
            let mut s = from_parts(&[b""], 0);
            let mut want = Vec::new();
            for _ in 0..8 {
                // Il secondo operando è `s` stessa: ne vale il contenuto di partenza.
                let list = [ab, s];
                let old = want.clone();
                let mut out = s;
                koli_append(s.word, s.tail, list.as_ptr(), 2, 0, &mut out);
                s = out;
                want.extend_from_slice(b"ab");
                want.extend_from_slice(&old);
                assert_eq!(bytes(&s), want);
                assert_eq!(s.is_small(), want.len() <= SMALL);
            }
            let t = from_parts(&[b"x"], 0);
            let mut u = t;
            koli_append_slice(t.word, t.tail, s.word, s.tail, 0, 2, 0, &mut u);
            assert!(u.is_small());
            assert_eq!(bytes(&u), b"xab");
            assert!(try_release(s));
        }
    }

    #[test]
    fn numbers_follow_the_koli_rule() {
        for (text, want) in [
            ("5", Some(5.0)),
            ("-5.5", Some(-5.5)),
            ("1_000.5", Some(1000.5)),
            ("1e300", Some(1e300)),
            ("1.5e-7", Some(1.5e-7)),
            ("inf", Some(f64::INFINITY)),
            ("-inf", Some(f64::NEG_INFINITY)),
            ("+1", None),
            (".5", None),
            ("1.", None),
            ("infinity", None),
            ("nan", None),
            ("1E3", Some(1000.0)),
            ("1.5e+3", Some(1500.0)),
            ("-2E-2", Some(-0.02)),
            ("1e+", None),
            ("1E", None),
            ("1e+-5", None),
            ("1__0", None),
            ("_1", None),
            ("1_", None),
            (" 1", None),
            ("1 ", None),
            ("", None),
            ("-", None),
            ("1e999", None),
        ] {
            assert_eq!(parse_f64(text.as_bytes()), want, "{text:?}");
        }
        assert!(parse_f64(b"NaN").is_some_and(f64::is_nan));
        assert_eq!(parse_i64(b"-9223372036854775808"), Some(i64::MIN));
        for bad in ["9223372036854775808", "+1", "1_000", "1.0", "", "-", " 1"] {
            assert_eq!(parse_i64(bad.as_bytes()), None, "{bad:?}");
        }
    }

    #[test]
    fn numbers_are_read_like_rust() {
        let mut seed = 88_172_645_463_325_252u64;
        for _ in 0..500_000 {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            let digits = (seed >> 8) % 10u64.pow(1 + (seed % 19) as u32);
            let mut text = digits.to_string();
            let point = (seed >> 50) as usize % (text.len() + 1);
            assert_eq!(parse_i64(text.as_bytes()), text.parse().ok(), "{text}");
            if point > 0 && point < text.len() {
                text.insert(point, '.');
            }
            for text in [format!("-{text}"), format!("0{text}"), text] {
                let want = text.parse().map(f64::to_bits).ok();
                let got = parse_f64(text.as_bytes()).map(f64::to_bits);
                assert_eq!(got, want, "{text}");
            }
        }
        for bad in [
            "", "-", ".", "1.", ".5", "-.5", "1..2", "1.2.3", " 1", "1 ", "+1", "--1",
        ] {
            assert_eq!(parse_f64(bad.as_bytes()), None, "{bad:?}");
        }
        assert_eq!(
            parse_f64(b"-0").map(f64::to_bits),
            Some((-0.0f64).to_bits())
        );
    }

    #[test]
    fn short_numbers_are_read_like_long_ones() {
        // Ogni testo fino a cinque byte fatto di questi, e a caso fino a quindici.
        const SOME: &[u8] = b"-.09_:/e\0\xff";
        let check = |text: &[u8]| {
            let s = small(text);
            assert_eq!(s.whole_number(), parse_i64(text), "{text:?}");
            if let Some(v) = s.real_number() {
                let want = parse_f64(text).map(f64::to_bits);
                assert_eq!(Some(v.to_bits()), want, "{text:?}");
            } else {
                assert_eq!(short_f64(text), None, "{text:?}");
            }
        };
        for n in 0..=5u32 {
            for i in 0..SOME.len().pow(n) {
                let text: Vec<u8> = (0..n)
                    .map(|k| SOME[i / SOME.len().pow(k) % SOME.len()])
                    .collect();
                check(&text);
            }
        }
        let mut seed = 88_172_645_463_325_252u64;
        let mut random = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed as usize
        };
        for _ in 0..1_000_000 {
            let mut text: Vec<u8> = (0..1 + random() % SMALL)
                .map(|_| b'0' + (random() % 10) as u8)
                .collect();
            for _ in 0..random() % 3 {
                let at = random() % text.len();
                text[at] = b"-..,x"[random() % 5];
            }
            check(&text);
        }
    }

    #[test]
    fn whole_numbers_are_written_like_rust() {
        let check = |v: i64| {
            let mut out = Str { word: 0, tail: 0 };
            // SAFETY: `out` è scrivibile, e la stringa è viva fino a `try_release`.
            unsafe {
                koli_to_str_i64(v, 0, &mut out);
                let want = v.to_string();
                assert_eq!(bytes(&out), want.as_bytes());
                assert_eq!(out.is_small(), want.len() <= SMALL);
                assert!(try_release(out));
                assert_eq!(runtime::decimal(v, &mut [0; 20]), want.as_bytes());
            }
        };
        for v in 0..200_000 {
            check(v);
            check(-v);
        }
        for power in (0..19).map(|k| 10i64.pow(k)) {
            for v in [power - 1, power, power + 1, 9 * (power / 10)] {
                check(v);
                check(-v);
            }
        }
        let mut seed = 88_172_645_463_325_252u64;
        for _ in 0..500_000 {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            check(seed as i64 >> (seed % 64));
        }
        check(i64::MIN);
        check(i64::MAX);
    }

    #[test]
    fn printed_floats_parse_back() {
        let mut bits = vec![
            0u64,
            1,
            (-0.0f64).to_bits(),
            f64::INFINITY.to_bits(),
            f64::NEG_INFINITY.to_bits(),
            f64::MAX.to_bits(),
            f64::MIN_POSITIVE.to_bits(),
        ];
        let mut x = 0x9E37_79B9_7F4A_7C15u64;
        for _ in 0..100_000 {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            bits.push(x);
            // Subnormali.
            bits.push(x >> 12);
        }
        for b in bits {
            let v = f64::from_bits(b);
            let back = parse_f64(format!("{v:?}").as_bytes()).expect("si rilegge");
            if v.is_nan() {
                assert!(back.is_nan());
            } else {
                assert_eq!(back.to_bits(), b, "{v:?}");
            }
        }
    }

    #[test]
    fn hashes_depend_on_every_byte_and_on_the_seed() {
        let text: Vec<u8> = (0..200u8).collect();
        let hash = |t: &[u8], seed: i64| {
            let s = from_parts(&[t], 0);
            // SAFETY: `s` è viva, e poi si rilascia una volta sola.
            unsafe {
                let h = koli_hash(s.word, s.tail, seed);
                assert!(try_release(s));
                h
            }
        };
        for seed in [0, 1, -1, 0x1234_5678_9abc_def0] {
            let mut seen = std::collections::HashSet::new();
            let mut low = std::collections::HashSet::new();
            for len in 0..text.len() {
                assert_eq!(hash(&text[..len], seed), hash(&text[..len], seed));
                assert!(seen.insert(hash(&text[..len], seed)), "{len}");
                for i in 0..len {
                    let mut other = text[..len].to_vec();
                    other[i] ^= 1;
                    let h = hash(&other, seed);
                    assert!(seen.insert(h), "{len} {i}");
                    low.insert(h & 0xffff);
                }
            }
            // I bit bassi scelgono il posto: 19900 valori a caso ne toccano circa 17000.
            assert!(low.len() > 16_500, "{}", low.len());
        }
        assert_ne!(hash(b"key", 1), hash(b"key", 2));
    }
}
