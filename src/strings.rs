//! `str`: due parole. Fino a 15 byte sono la stringa stessa; oltre, il puntatore a
//! `{conteggio, lunghezza, capacità, byte...}`, con conteggio dei riferimenti
//! atomico, e la lunghezza. I letterali sono immortali.
//! Nessuna di queste funzioni può andare in panic.

use std::io::Read;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};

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
/// se dietro c'è ancora testo, bastano una lettura di 16 byte e una maschera.
pub fn piece(all: &[u8], from: usize, to: usize, pos: i64) -> Str {
    let len = to - from;
    if len <= SMALL {
        if let Some(room) = all[from..].first_chunk::<16>() {
            let kept = u128::from_le_bytes(*room) & !(u128::MAX << (8 * len));
            let word = kept | (len as u128) << 120;
            return Str {
                word: word as i64,
                tail: (word >> 64) as i64,
            };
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
    let parts = items.iter().enumerate().flat_map(|(i, item)| {
        let before: &[u8] = if i > 0 { sep } else { b"" };
        [before, bytes(item)]
    });
    if total <= SMALL {
        let mut word = [0u8; SMALL];
        let mut len = 0;
        for part in parts {
            word[len..len + part.len()].copy_from_slice(part);
            len += part.len();
        }
        return small(&word[..len]);
    }
    let block = new_block(total, pos);
    for part in parts {
        append_part(block, part);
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
    // Le cifre dall'ultima, senza passare da un testo di Rust.
    out.write(from_parts(&[runtime::decimal(v, &mut [0; 20])], pos));
}

/// # Safety
/// `out` è scrivibile.
pub unsafe extern "C" fn koli_to_str_f64(v: f64, pos: i64, out: *mut Str) {
    out.write(from_parts(&[runtime::shortest(v, &mut [0; 32])], pos));
}

/// # Safety
/// `out` è scrivibile.
pub unsafe extern "C" fn koli_to_str_bool(v: i64, pos: i64, out: *mut Str) {
    out.write(from_parts(&[(v != 0).to_string().as_bytes()], pos));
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

/// Ciò che produce `to_str` di un numero, e i letterali koli con `-` facoltativo.
pub fn parse_f64(s: &[u8]) -> Option<f64> {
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
    parse_i64(bytes(&Str { word, tail })).unwrap_or(other)
}

/// # Safety
/// Le parole sono di una stringa viva.
pub unsafe extern "C" fn koli_parse_f64(word: i64, tail: i64, other: f64) -> f64 {
    parse_f64(bytes(&Str { word, tail })).unwrap_or(other)
}

/// Tutto lo standard input la prima volta, poi la stringa vuota.
///
/// # Safety
/// `out` è scrivibile.
pub unsafe extern "C" fn koli_read_input(pos: i64, out: *mut Str) {
    static READ: AtomicBool = AtomicBool::new(false);
    let mut input = Vec::new();
    // Chi scrive l'input può aspettare ciò che il programma ha già stampato.
    runtime::flush();
    if !READ.swap(true, Ordering::Relaxed) {
        if let Err(e) = std::io::stdin().read_to_end(&mut input) {
            if e.kind() == std::io::ErrorKind::OutOfMemory {
                koli_trap(T_LENGTH, pos);
            }
            input.clear();
        }
    }
    out.write(from_parts(&[&input], pos));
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
}
