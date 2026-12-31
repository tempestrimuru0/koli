//! Le funzioni di libreria su array e testi chiamate dal codice generato.
//! Nessuna di queste può andare in panic.

use std::cell::Cell;
use std::io::Write;

use crate::float;
use crate::hardware;
use crate::runtime::{self, koli_trap, Line, T_BYTE, T_LENGTH, T_PANIC, T_SEPARATOR};
use crate::sort;
use crate::strings::{
    bytes, from_parts, joined, koli_release, parse_f64, parse_i64, piece, try_retain, try_rewrite,
    Str,
};

/// Come sono fatti gli elementi di un array, o un valore di `print`.
pub const I64: i64 = 0;
pub const F64: i64 = 1;
pub const STR: i64 = 2;
pub const BOOL: i64 = 3;

/// Un bit per ognuno dei 16 byte, a uno se è uguale a un byte di `any`.
#[inline]
fn mask<const N: usize>(chunk: &[u8; 16], any: [u8; N]) -> u32 {
    #[cfg(target_arch = "x86_64")]
    // SAFETY: SSE2 c'è in ogni x86-64, e `chunk` ha 16 byte.
    unsafe {
        use std::arch::x86_64::*;
        let bytes = _mm_loadu_si128(chunk.as_ptr().cast());
        let mut found = _mm_setzero_si128();
        for b in any {
            let equal = _mm_cmpeq_epi8(bytes, _mm_set1_epi8(b as i8));
            found = _mm_or_si128(found, equal);
        }
        _mm_movemask_epi8(found) as u32
    }
    #[cfg(not(target_arch = "x86_64"))]
    chunk
        .iter()
        .enumerate()
        .fold(0, |m, (i, b)| m | u32::from(any.contains(b)) << i)
}

/// Chiama `f` con la posizione di ogni byte uguale a `b`, da sinistra, finché `f` rende
/// vero. Sedici byte per volta.
fn each_byte(s: &[u8], b: u8, mut f: impl FnMut(usize) -> bool) {
    if let Some(at) = hardware::each_match(s, &[b], &mut f) {
        // Resta meno di un blocco largo.
        return each_byte_from(s, at, b, f);
    }
    each_byte_from(s, 0, b, f);
}

/// `each_byte` da `start` in poi.
fn each_byte_from(all: &[u8], start: usize, b: u8, mut f: impl FnMut(usize) -> bool) {
    let s = &all[start..];
    let mut f = |i| f(start + i);
    let (chunks, rest) = s.as_chunks::<16>();
    for (i, chunk) in chunks.iter().enumerate() {
        let mut found = mask(chunk, [b]);
        while found != 0 {
            if !f(16 * i + found.trailing_zeros() as usize) {
                return;
            }
            found &= found - 1;
        }
    }
    let done = 16 * chunks.len();
    for (i, &x) in rest.iter().enumerate() {
        if x == b && !f(done + i) {
            return;
        }
    }
}

/// Oltre questa lunghezza confrontare ogni posizione possibile può costare `|s| * |sep|`.
const LONG_PATTERN: usize = 64;

/// Chiama `f` con la posizione di ogni `sep`, non vuoto, da sinistra e senza
/// sovrapposizioni, finché `f` rende vero. In tempo lineare.
pub(crate) fn each_match(s: &[u8], sep: &[u8], mut f: impl FnMut(usize) -> bool) {
    let m = sep.len();
    match *sep {
        [] => return,
        [b] => return each_byte(s, b, f),
        _ if m > s.len() => return,
        _ if m > LONG_PATTERN => return each_long(s, sep, f),
        _ => {}
    }
    // I candidati hanno al loro posto il primo byte, quello di mezzo e l'ultimo: con al
    // più tre byte sono tutto `sep`.
    let (middle, last) = (m / 2, m - 1);
    let starts = s.len() - last;
    let mut next = 0;
    // I blocchi larghi, se il processore li ha; il resto qui sotto, da dove finiscono.
    let mut give = |i: usize| {
        next = i + m;
        f(i)
    };
    let mut at = hardware::each_match(s, sep, &mut give).unwrap_or(0);
    while at < starts {
        // L'ultimo giro riguarda anche posizioni già viste: si tolgono.
        let Some(end) = starts.checked_sub(16) else {
            break;
        };
        let from = at.min(end);
        let near = |by: usize| s[from + by..].first_chunk::<16>().unwrap_or(&[0; 16]);
        let mut found = mask(near(0), [sep[0]])
            & mask(near(middle), [sep[middle]])
            & mask(near(last), [sep[last]]);
        found &= u32::MAX << (at - from);
        while found != 0 {
            let i = from + found.trailing_zeros() as usize;
            if i >= next && (m <= 3 || s[i..i + m] == *sep) {
                if !f(i) {
                    return;
                }
                next = i + m;
            }
            found &= found - 1;
        }
        at = from + 16;
    }
    for i in at..starts {
        if i >= next && s[i] == sep[0] && s[i..i + m] == *sep {
            if !f(i) {
                return;
            }
            next = i + m;
        }
    }
}

/// La prima posizione di `sep` in `s`. Un byte solo, come la fine di una riga, è spesso
/// vicino: si guarda prima lì.
fn first_match(s: &[u8], sep: &[u8]) -> Option<usize> {
    if let [b] = *sep {
        for (i, chunk) in s.as_chunks::<16>().0.iter().take(2).enumerate() {
            let here = mask(chunk, [b]);
            if here != 0 {
                return Some(16 * i + here.trailing_zeros() as usize);
            }
        }
    }
    let mut found = None;
    each_match(s, sep, |i| {
        found = Some(i);
        false
    });
    found
}

/// Come `each_match`, con Knuth, Morris e Pratt: per i testi cercati lunghi.
fn each_long(s: &[u8], sep: &[u8], mut f: impl FnMut(usize) -> bool) {
    // `back[i]`: il più lungo bordo proprio di `sep[..=i]`.
    let mut back = Vec::new();
    if back.try_reserve_exact(sep.len()).is_err() {
        // Senza memoria per la tabella si prova ogni posizione.
        let mut at = 0;
        while at + sep.len() <= s.len() {
            if s[at..].starts_with(sep) {
                if !f(at) {
                    return;
                }
                at += sep.len();
            } else {
                at += 1;
            }
        }
        return;
    }
    back.resize(sep.len(), 0);
    let mut k = 0;
    for i in 1..sep.len() {
        while k > 0 && sep[i] != sep[k] {
            k = back[k - 1];
        }
        k += usize::from(sep[i] == sep[k]);
        back[i] = k;
    }
    let mut k = 0;
    for (i, &b) in s.iter().enumerate() {
        while k > 0 && b != sep[k] {
            k = back[k - 1];
        }
        k += usize::from(b == sep[k]);
        if k == sep.len() {
            if !f(i + 1 - k) {
                return;
            }
            k = 0;
        }
    }
}

/// Un array di `count` pezzi di `all` in costruzione: `give` ne scrive uno per volta.
struct Pieces<'a> {
    all: &'a [u8],
    data: *mut u8,
    count: usize,
    at: usize,
    pos: i64,
}

impl<'a> Pieces<'a> {
    fn new(all: &'a [u8], count: usize, pos: i64) -> Self {
        let data = runtime::koli_new(count as i64, std::mem::size_of::<Str>() as i64, pos);
        Pieces {
            all,
            data,
            count,
            at: 0,
            pos,
        }
    }

    /// Il prossimo pezzo, `all[from..to]`.
    fn give(&mut self, from: usize, to: usize) {
        if self.at < self.count {
            let part = piece(self.all, from, to, self.pos);
            // SAFETY: l'array ha `count` posti.
            unsafe { self.data.cast::<Str>().add(self.at).write(part) };
            self.at += 1;
        }
    }

    /// L'array, pieno, con la sua lunghezza in `len`.
    ///
    /// # Safety
    /// `len` è scrivibile.
    unsafe fn done(self, len: *mut i64) -> *mut u8 {
        len.write(self.count as i64);
        self.data
    }
}

/// `split(s, sep)`: un array nuovo di stringhe, la cui lunghezza va in `len`.
///
/// # Safety
/// Le parole sono di due stringhe vive, `len` è scrivibile.
pub unsafe extern "C" fn koli_str_split(
    word: i64,
    tail: i64,
    sep_word: i64,
    sep_tail: i64,
    len: *mut i64,
    pos: i64,
) -> *mut u8 {
    let sep = Str {
        word: sep_word,
        tail: sep_tail,
    };
    let sep = bytes(&sep);
    if sep.is_empty() {
        koli_trap(T_SEPARATOR, pos);
    }
    let s = Str { word, tail };
    let s = bytes(&s);
    // Due passate: prima quanti pezzi, così l'array nasce della misura giusta.
    let mut count = 1;
    each_match(s, sep, |_| {
        count += 1;
        true
    });
    let mut out = Pieces::new(s, count, pos);
    let mut from = 0;
    each_match(s, sep, |i| {
        out.give(from, i);
        from = i + sep.len();
        true
    });
    out.give(from, s.len());
    out.done(len)
}

/// Ordine crescente; per `f64` quello totale di IEEE, per `str` quello dei byte.
///
/// # Safety
/// `data` ha `len` elementi del tipo `kind`.
pub unsafe extern "C" fn koli_sort(data: *mut u8, len: i64, kind: i64) {
    let len = len as usize;
    // Elementi uguali sono indistinguibili: l'ordinamento può non essere stabile.
    match kind {
        I64 => sort::ints(std::slice::from_raw_parts_mut(data.cast::<i64>(), len)),
        // Ogni NaN va in fondo, qualunque sia il segno: che il ciclo vettoriale
        // e quello normale ne diano di segno diverso non si può osservare.
        F64 => sort_floats(std::slice::from_raw_parts_mut(data.cast::<f64>(), len)),
        _ => sort::texts(std::slice::from_raw_parts_mut(data.cast::<Str>(), len)),
    }
}

/// L'ordine totale di IEEE sui numeri, poi tutti i NaN. I confronti fra interi
/// costano meno di `total_cmp` a ogni confronto: ogni numero diventa per il tempo
/// dell'ordinamento l'intero che ha il suo stesso posto.
fn sort_floats(a: &mut [f64]) {
    let mut n = a.len();
    let mut i = 0;
    while i < n {
        if a[i].is_nan() {
            n -= 1;
            a.swap(i, n);
        } else {
            i += 1;
        }
    }
    // SAFETY: `f64` e `i64` hanno la stessa misura e lo stesso allineamento, e ogni
    // bit è valido nei due.
    let keys = unsafe { std::slice::from_raw_parts_mut(a.as_mut_ptr().cast::<i64>(), n) };
    // Nei negativi si invertono i bit dopo il segno; rifarlo li rimette com'erano.
    let flip = |x: &mut i64| *x ^= ((*x >> 63) as u64 >> 1) as i64;
    keys.iter_mut().for_each(flip);
    sort::ints(keys);
    keys.iter_mut().for_each(flip);
}

/// Il primo elemento uguale a `value`, o -1. Fra `f64` vale `==`.
///
/// # Safety
/// `data` ha `len` elementi del tipo `kind`, e `value` è un valore di quel tipo;
/// di una stringa `tail` è la seconda parola.
pub unsafe extern "C" fn koli_index_of(
    data: *const u8,
    len: i64,
    value: i64,
    tail: i64,
    kind: i64,
) -> i64 {
    let len = len as usize;
    let found = match kind {
        I64 => std::slice::from_raw_parts(data.cast::<i64>(), len)
            .iter()
            .position(|&x| x == value),
        F64 => {
            let value = f64::from_bits(value as u64);
            std::slice::from_raw_parts(data.cast::<f64>(), len)
                .iter()
                .position(|&x| x == value)
        }
        BOOL => std::slice::from_raw_parts(data, len)
            .iter()
            .position(|&x| i64::from(x) == value),
        _ => {
            let value = Str { word: value, tail };
            let want = bytes(&value);
            std::slice::from_raw_parts(data.cast::<Str>(), len)
                .iter()
                .position(|x| bytes(x) == want)
        }
    };
    found.map_or(-1, |i| i as i64)
}

/// `print` con più valori: `list` ha `n` terne (tipo, valore, seconda parola
/// di una stringa). La riga si scrive in una sola operazione.
///
/// # Safety
/// `list` ha `3 * n` parole, e ogni stringa indicata è viva.
pub unsafe extern "C" fn koli_print_many(list: *const i64, n: i64) {
    thread_local!(static LINE: Cell<Vec<u8>> = const { Cell::new(Vec::new()) });
    let list = std::slice::from_raw_parts(list, 3 * n as usize);
    if let Some(mut line) = Line::start() {
        let fits = list
            .as_chunks::<3>()
            .0
            .iter()
            .all(|&[kind, value, tail]| match kind {
                I64 => line.put_i64(value),
                F64 => line.put_f64(f64::from_bits(value as u64)),
                BOOL => line.put(if value != 0 { b"true" } else { b"false" }),
                _ => line.put(bytes(&Str { word: value, tail })),
            });
        if fits {
            return line.end();
        }
    }
    // La riga di prima presta il suo spazio a questa.
    let mut line = LINE.take();
    line.clear();
    for &[kind, value, tail] in list.as_chunks::<3>().0 {
        // Scrivere in un `Vec` non fallisce.
        let _ = match kind {
            I64 => line.write_all(runtime::decimal(value, &mut [0; 20])),
            F64 => line.write_all(
                float::shortest(f64::from_bits(value as u64), &mut [0; float::ROOM])
                    .bytes(&mut [0; 16]),
            ),
            BOOL => write!(line, "{}", value != 0),
            _ => {
                let text = Str { word: value, tail };
                let text = bytes(&text);
                if line.try_reserve(text.len()).is_err() {
                    // Il processo sta per finire: le righe di prima escono.
                    runtime::flush();
                }
                line.write_all(text)
            }
        };
    }
    runtime::print_line(&line);
    LINE.set(line);
}

/// Vero se `parse_i64` riuscirebbe.
///
/// # Safety
/// Le parole sono di una stringa viva.
pub unsafe extern "C" fn koli_is_i64(word: i64, tail: i64) -> i64 {
    i64::from(parse_i64(bytes(&Str { word, tail })).is_some())
}

/// Vero se `parse_f64` riuscirebbe.
///
/// # Safety
/// Le parole sono di una stringa viva.
pub unsafe extern "C" fn koli_is_f64(word: i64, tail: i64) -> i64 {
    i64::from(parse_f64(bytes(&Str { word, tail })).is_some())
}

/// I byte che `fields` e `trim` considerano spazio.
const BLANKS: [u8; 4] = *b" \t\r\n";

fn blank(b: &u8) -> bool {
    BLANKS.contains(b)
}

/// Il primo posto di `s` da `at` in poi con uno spazio, o senza se `wanted` è falso;
/// `s.len()` se non c'è.
fn seek(s: &[u8], mut at: usize, wanted: bool) -> usize {
    let found = |chunk| mask(chunk, BLANKS) ^ if wanted { 0 } else { 0xffff };
    while let Some(chunk) = s.get(at..).and_then(<[u8]>::first_chunk) {
        let here = found(chunk);
        if here != 0 {
            return at + here.trailing_zeros() as usize;
        }
        at += 16;
    }
    let rest = s.get(at..).unwrap_or(&[]);
    match s.last_chunk() {
        // Gli ultimi 16 byte, senza quelli prima di `at`.
        Some(chunk) if !rest.is_empty() => {
            let here = found(chunk) >> (16 - rest.len());
            if here == 0 {
                s.len()
            } else {
                at + here.trailing_zeros() as usize
            }
        }
        _ => rest
            .iter()
            .position(|b| blank(b) == wanted)
            .map_or(s.len(), |i| at + i),
    }
}

/// Quanti pezzi dà `fields`: uno comincia a ogni byte che non è spazio dopo uno che lo è.
fn count_fields(s: &[u8]) -> usize {
    let first = usize::from(s.first().is_some_and(|b| !blank(b)));
    first
        + s.windows(2)
            .filter(|w| blank(&w[0]) && !blank(&w[1]))
            .count()
}

/// I pezzi di `s` separati da spazi, tab e `\r`, senza pezzi vuoti.
///
/// # Safety
/// Le parole sono di una stringa viva; `len` è scrivibile.
pub unsafe extern "C" fn koli_fields(word: i64, tail: i64, len: *mut i64, pos: i64) -> *mut u8 {
    let s = Str { word, tail };
    let s = bytes(&s);
    let mut out = Pieces::new(s, count_fields(s), pos);
    let mut from = 0;
    for (i, b) in s.iter().enumerate() {
        if blank(b) {
            if i > from {
                out.give(from, i);
            }
            from = i + 1;
        }
    }
    if s.len() > from {
        out.give(from, s.len());
    }
    out.done(len)
}

/// Il primo campo di `s` da `from` in poi, come inizio e fine.
fn field_from(s: &[u8], from: usize) -> Option<(usize, usize)> {
    let start = seek(s, from, false);
    (start < s.len()).then(|| (start, seek(s, start, true)))
}

/// Quanti campi stanno nello spazio di `koli_fields_into`.
const ROOM: usize = 8;

/// `fields` di una variabile che non scappa: i pezzi vanno in `space` se sono al
/// più `ROOM`, altrimenti in un array come quello di `koli_fields`.
///
/// # Safety
/// La stringa è viva, `space` ha `ROOM` posti, `len` è scrivibile.
pub unsafe extern "C" fn koli_fields_into(
    word: i64,
    tail: i64,
    space: *mut Str,
    len: *mut i64,
    pos: i64,
) -> *mut u8 {
    let s = Str { word, tail };
    let all = bytes(&s);
    // Gli inizi e le fini dei pezzi, alternati: i posti dove si passa da uno spazio a un
    // altro byte o viceversa. Fuori dal testo è come se ci fossero spazi.
    let mut edges = [0; 2 * ROOM];
    let mut count = 0;
    let mut inside = 0;
    for at in (0..all.len()).step_by(16) {
        let rest = all.len() - at;
        let blanks = if let Some(chunk) = all[at..].first_chunk() {
            mask(chunk, BLANKS)
        } else if let Some(chunk) = all.last_chunk() {
            mask(chunk, BLANKS) >> (16 - rest) | 0xffff << rest
        } else {
            mask(&s.words(), BLANKS) | 0xffff << rest
        };
        let text = !blanks & 0xffff;
        let mut changes = text ^ (text << 1 | inside) & 0xffff;
        inside = text >> 15;
        while changes != 0 {
            let Some(edge) = edges.get_mut(count) else {
                return koli_fields(word, tail, len, pos);
            };
            *edge = at + changes.trailing_zeros() as usize;
            count += 1;
            changes &= changes - 1;
        }
    }
    if inside == 1 {
        // L'ultimo pezzo arriva in fondo: il suo inizio c'è, quindi c'è anche il posto.
        edges[count] = all.len();
        count += 1;
    }
    let count = count / 2;
    for (i, &[start, end]) in edges.as_chunks::<2>().0[..count].iter().enumerate() {
        space.add(i).write(piece(all, start, end, pos));
    }
    len.write(count as i64);
    space.cast()
}

/// Libera ciò che ha dato `koli_fields_into`: le stringhe e, se non sta in
/// `space`, l'array.
///
/// # Safety
/// `data` e `len` vengono da `koli_fields_into` con lo stesso `space`.
pub unsafe extern "C" fn koli_fields_free(data: *mut u8, len: i64, space: *mut u8) {
    if data != space {
        runtime::verify(data);
    }
    for i in 0..len as usize {
        let s = data.cast::<Str>().add(i).read();
        koli_release(s.word, s.tail);
    }
    if data != space {
        runtime::free_block(data, std::mem::size_of::<Str>() as i64);
    }
}

/// Lo stato di `for x in split/fields`: un `[str]` con il pezzo corrente (ancora
/// vuoto), il testo e il separatore, di cui l'array prende un riferimento in più.
///
/// # Safety
/// `s` e `sep` sono stringhe vive.
unsafe fn walk_start(s: Str, sep: Str, pos: i64) -> *mut u8 {
    let data = runtime::koli_new(3, std::mem::size_of::<Str>() as i64, pos);
    if !(try_retain(s, 1) && try_retain(sep, 1)) {
        runtime::corrupted();
    }
    let slots = data.cast::<Str>();
    slots.write(from_parts(&[], pos));
    slots.add(1).write(s);
    slots.add(2).write(sep);
    data
}

/// # Safety
/// Le parole sono di due stringhe vive.
pub unsafe extern "C" fn koli_split_start(
    word: i64,
    tail: i64,
    sep_word: i64,
    sep_tail: i64,
    pos: i64,
) -> *mut u8 {
    let sep = Str {
        word: sep_word,
        tail: sep_tail,
    };
    if bytes(&sep).is_empty() {
        koli_trap(T_SEPARATOR, pos);
    }
    walk_start(Str { word, tail }, sep, pos)
}

/// # Safety
/// Le parole sono di una stringa viva.
pub unsafe extern "C" fn koli_fields_start(word: i64, tail: i64, pos: i64) -> *mut u8 {
    walk_start(Str { word, tail }, from_parts(&[], pos), pos)
}

/// `len(split(s, sep))`, senza fare i pezzi.
///
/// # Safety
/// Le parole sono di due stringhe vive.
pub unsafe extern "C" fn koli_split_count(
    word: i64,
    tail: i64,
    sep_word: i64,
    sep_tail: i64,
    pos: i64,
) -> i64 {
    let sep = Str {
        word: sep_word,
        tail: sep_tail,
    };
    let sep = bytes(&sep);
    if sep.is_empty() {
        koli_trap(T_SEPARATOR, pos);
    }
    let mut count = 1;
    each_match(bytes(&Str { word, tail }), sep, |_| {
        count += 1;
        true
    });
    count
}

/// `len(fields(s))`, senza fare i pezzi.
///
/// # Safety
/// Le parole sono di una stringa viva.
pub unsafe extern "C" fn koli_fields_count(word: i64, tail: i64) -> i64 {
    count_fields(bytes(&Str { word, tail })) as i64
}

/// Il pezzo `all[from..to]` al posto di quello nel primo posto.
///
/// # Safety
/// `slot` è il primo posto di `walk_start`.
unsafe fn walk_give(slot: *mut Str, all: &[u8], from: usize, to: usize, pos: i64) {
    if try_rewrite(&mut *slot, &all[from..to]) {
        return;
    }
    let part = piece(all, from, to, pos);
    let old = slot.replace(part);
    koli_release(old.word, old.tail);
}

/// Il prossimo pezzo di `split` dal cursore: va nel primo posto. Ritorna il
/// cursore successivo, che dopo l'ultimo pezzo vale `len + 1`; -1 se è finito.
///
/// # Safety
/// `data` viene da `koli_split_start`.
pub unsafe extern "C" fn koli_split_next(data: *mut u8, cursor: i64, pos: i64) -> i64 {
    let slots = data.cast::<Str>();
    let (s, sep) = (slots.add(1).read(), slots.add(2).read());
    let (all, sep) = (bytes(&s), bytes(&sep));
    let from = cursor as usize;
    let Some(rest) = all.get(from..) else {
        return -1;
    };
    let (to, next) = match first_match(rest, sep) {
        Some(i) => (from + i, from + i + sep.len()),
        None => (all.len(), all.len() + 1),
    };
    walk_give(slots, all, from, to, pos);
    next as i64
}

/// Come `koli_split_next`, per `fields`.
///
/// # Safety
/// `data` viene da `koli_fields_start`.
pub unsafe extern "C" fn koli_fields_next(data: *mut u8, cursor: i64, pos: i64) -> i64 {
    let slots = data.cast::<Str>();
    let s = slots.add(1).read();
    let all = bytes(&s);
    let Some((from, to)) = field_from(all, cursor as usize) else {
        return -1;
    };
    walk_give(slots, all, from, to, pos);
    // Anche dopo l'ultimo campo il cursore resta entro `len + 1`.
    to as i64 + 1
}

/// `s` senza spazi, tab, `\r` e a capo in testa e in coda.
///
/// # Safety
/// Le parole sono di una stringa viva, `out` è scrivibile.
pub unsafe extern "C" fn koli_trim(word: i64, tail: i64, pos: i64, out: *mut Str) {
    let s = Str { word, tail };
    if let Some(trimmed) = s.trimmed(|chunk| mask(chunk, BLANKS)) {
        out.write(trimmed);
        return;
    }
    let all = bytes(&s);
    let from = seek(all, 0, false);
    let to = all.iter().rposition(|b| !blank(b)).map_or(from, |i| i + 1);
    out.write(piece(all, from, to, pos));
}

/// # Safety
/// Le parole sono di due stringhe vive: il testo e ciò che si cerca.
pub unsafe extern "C" fn koli_starts_with(
    word: i64,
    tail: i64,
    part_word: i64,
    part_tail: i64,
) -> i64 {
    let part = Str {
        word: part_word,
        tail: part_tail,
    };
    i64::from(bytes(&Str { word, tail }).starts_with(bytes(&part)))
}

/// # Safety
/// Come `koli_starts_with`.
pub unsafe extern "C" fn koli_ends_with(
    word: i64,
    tail: i64,
    part_word: i64,
    part_tail: i64,
) -> i64 {
    let part = Str {
        word: part_word,
        tail: part_tail,
    };
    i64::from(bytes(&Str { word, tail }).ends_with(bytes(&part)))
}

/// La stringa di un solo byte.
///
/// # Safety
/// `out` è scrivibile.
pub unsafe extern "C" fn koli_chr(c: i64, pos: i64, out: *mut Str) {
    match u8::try_from(c) {
        Ok(b) => out.write(from_parts(&[&[b]], pos)),
        Err(_) => koli_trap(T_BYTE, pos),
    }
}

/// Gli elementi di un array in un solo testo, con un separatore fra l'uno e l'altro.
///
/// # Safety
/// `data` ha `len` elementi del tipo `kind`: di 1 byte se `bool`, di 16 se `str`, di
/// 8 altrimenti. Le parole sono del separatore, una stringa viva; `out` è scrivibile.
pub unsafe extern "C" fn koli_join(
    data: *const u8,
    len: i64,
    kind: i64,
    word: i64,
    tail: i64,
    pos: i64,
    out: *mut Str,
) {
    let sep = Str { word, tail };
    let sep = bytes(&sep);
    if kind == STR {
        // Dei testi si sa subito la lunghezza: si scrive direttamente nel blocco.
        let items = if len == 0 {
            &[][..]
        } else {
            std::slice::from_raw_parts(data.cast::<Str>(), len as usize)
        };
        out.write(joined(items, sep, pos));
        return;
    }
    let mut text = Vec::new();
    for i in 0..len as usize {
        // Un numero sta in 32 byte.
        if text.try_reserve(sep.len() + 32).is_err() {
            koli_trap(T_LENGTH, pos);
        }
        if i > 0 {
            text.extend_from_slice(sep);
        }
        let word = || data.cast::<i64>().add(i).read();
        // Scrivere in un `Vec` non fallisce.
        let _ = match kind {
            BOOL => write!(text, "{}", data.add(i).read() != 0),
            I64 => text.write_all(runtime::decimal(word(), &mut [0; 20])),
            _ => text.write_all(
                float::shortest(f64::from_bits(word() as u64), &mut [0; float::ROOM])
                    .bytes(&mut [0; 16]),
            ),
        };
    }
    out.write(from_parts(&[&text], pos));
}

/// Vero se `s` non è vuota e ogni suo byte è nell'insieme: 256 bit in 4 parole.
///
/// # Safety
/// Le parole sono di una stringa viva.
pub unsafe extern "C" fn koli_all_in(word: i64, tail: i64, a: i64, b: i64, c: i64, d: i64) -> i64 {
    let set = [a, b, c, d];
    let s = Str { word, tail };
    let s = bytes(&s);
    i64::from(
        !s.is_empty()
            && s.iter()
                .all(|&x| set[usize::from(x >> 6)] >> (x & 63) & 1 != 0),
    )
}

/// La posizione della prima `sub` dentro `s`, o -1.
///
/// # Safety
/// Le parole sono di due stringhe vive: il testo e ciò che si cerca.
pub unsafe extern "C" fn koli_find(word: i64, tail: i64, sub_word: i64, sub_tail: i64) -> i64 {
    let s = Str { word, tail };
    let sub = Str {
        word: sub_word,
        tail: sub_tail,
    };
    let (s, sub) = (bytes(&s), bytes(&sub));
    if sub.is_empty() {
        return 0;
    }
    first_match(s, sub).map_or(-1, |i| i as i64)
}

/// `panic(testo)`: ferma il programma con T08.
///
/// # Safety
/// Le parole sono di una stringa viva.
pub unsafe extern "C" fn koli_panic(word: i64, tail: i64, pos: i64) -> ! {
    let s = Str { word, tail };
    let text = bytes(&s);
    // Dentro un blocco di `par for` non ritorna: lo stampa il principale.
    crate::par::trap_with_text(T_PANIC, pos, Some(text));
    runtime::set_panic_text(text);
    runtime::die(T_PANIC, pos)
}

/// Un errore arrivato in fondo a `main`: si scrive e si esce con 1.
///
/// # Safety
/// Le parole sono di una stringa viva.
pub unsafe extern "C" fn koli_fail(word: i64, tail: i64) -> ! {
    let s = Str { word, tail };
    runtime::flush();
    let mut line = b"error: ".to_vec();
    line.extend_from_slice(bytes(&s));
    line.push(b'\n');
    let _ = std::io::stderr().write_all(&line);
    std::process::exit(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parts<'a>(s: &'a [u8], sep: &[u8]) -> Vec<&'a [u8]> {
        let mut out = Vec::new();
        let mut from = 0;
        each_match(s, sep, |i| {
            out.push(&s[from..i]);
            from = i + sep.len();
            true
        });
        out.push(&s[from..]);
        out
    }

    #[test]
    fn finds_like_rust() {
        // Alfabeti piccoli, perché ci siano molte corrispondenze e quasi corrispondenze.
        let mut x = 0x9E37_79B9_7F4A_7C15u64;
        let mut next = |n: u64| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x % n
        };
        // Anche oltre i 128 byte, da dove si guarda a blocchi larghi.
        for round in 0..60_000 {
            let letters = 1 + next(3);
            let mut text = |len: u64| -> String {
                (0..len)
                    .map(|_| char::from(b'a' + next(letters) as u8))
                    .collect()
            };
            let s = text(round % 401);
            let sep = text(
                1 + if round % 5 == 0 {
                    round % 66
                } else {
                    round % 7
                },
            );
            let want: Vec<usize> = s.match_indices(&sep).map(|m| m.0).collect();
            let mut got = Vec::new();
            each_match(s.as_bytes(), sep.as_bytes(), |i| {
                got.push(i);
                true
            });
            assert_eq!(got, want, "{s:?} {sep:?}");
            let mut first = None;
            each_match(s.as_bytes(), sep.as_bytes(), |i| {
                first = Some(i);
                false
            });
            assert_eq!(first, s.find(&sep), "{s:?} {sep:?}");
            assert_eq!(first_match(s.as_bytes(), sep.as_bytes()), first);
        }
    }

    #[test]
    fn short_lists_of_fields_are_the_same() {
        let mut seed = 3u64;
        for _ in 0..200_000 {
            let mut next = || {
                seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
                (seed >> 40) as usize
            };
            let (len, dense) = (next() % 70, 1 + next() % 20);
            let s: Vec<u8> = (0..len)
                .map(|_| {
                    if next() % dense == 0 {
                        BLANKS[next() % 4]
                    } else {
                        [b'a', 0, 0xff][next() % 3]
                    }
                })
                .collect();
            let owned = from_parts(&[&s], 0);
            let empty = Str { word: 0, tail: 0 };
            let mut space = [empty; ROOM];
            let (mut n, mut m) = (0, 0);
            // SAFETY: `owned` è viva, e gli elenchi si liberano una volta sola.
            unsafe {
                let place = space.as_mut_ptr();
                let few = koli_fields_into(owned.word, owned.tail, place, &mut n, 0);
                let all = koli_fields(owned.word, owned.tail, &mut m, 0);
                assert_eq!(n, m, "{s:?}");
                assert_eq!(few == place.cast(), n <= ROOM as i64, "{s:?}");
                for i in 0..n as usize {
                    let (a, b) = (&*few.cast::<Str>().add(i), &*all.cast::<Str>().add(i));
                    assert_eq!(bytes(a), bytes(b), "{s:?}");
                    assert_eq!(a.is_small(), b.is_small());
                    assert!(!a.is_small() || a == b);
                }
                koli_fields_free(few, n, place.cast());
                koli_fields_free(all, m, std::ptr::null_mut());
                koli_release(owned.word, owned.tail);
            }
        }
    }

    #[test]
    fn blanks_are_found_like_rust() {
        let is_blank = |b: &u8| matches!(b, b' ' | b'\t' | b'\r' | b'\n');
        let mut seed = 7u64;
        for _ in 0..200_000 {
            let mut next = || {
                seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
                (seed >> 40) as usize
            };
            let (len, dense) = (next() % 50, 1 + next() % 12);
            let s: Vec<u8> = (0..len)
                .map(|_| {
                    if next() % dense == 0 {
                        BLANKS[next() % 4]
                    } else {
                        [b'a', 0, 0xff, b'!', 0x1f, 0x0b][next() % 6]
                    }
                })
                .collect();
            for at in 0..=len + 1 {
                for wanted in [true, false] {
                    let rest = s.get(at..).unwrap_or(&[]);
                    let want = rest.iter().position(|b| is_blank(b) == wanted);
                    let got = seek(&s, at, wanted);
                    match want {
                        Some(i) => assert_eq!(got, at + i, "{s:?} {at}"),
                        None => assert!(got >= s.len(), "{s:?} {at}"),
                    }
                }
            }
            let owned = from_parts(&[&s], 0);
            let mut out = Str { word: 0, tail: 0 };
            // SAFETY: `owned` è viva e `out` scrivibile.
            unsafe {
                koli_trim(owned.word, owned.tail, 0, &mut out);
                let start = s.iter().position(|b| !is_blank(b)).unwrap_or(len);
                let end = s
                    .iter()
                    .rposition(|b| !is_blank(b))
                    .map_or(start, |i| i + 1);
                assert_eq!(bytes(&out), &s[start..end]);
                // Una forma sola per ogni testo.
                assert_eq!(out.is_small(), end - start <= 15);
                if out.is_small() {
                    assert_eq!(out, crate::strings::small(&s[start..end]));
                }
                koli_release(out.word, out.tail);
                koli_release(owned.word, owned.tail);
            }
        }
    }

    #[test]
    fn splits_like_rust() {
        let texts = [
            "",
            "a",
            ",",
            "a,,b",
            ",a,",
            "aaaaa",
            "abababab",
            "aabaabaaab",
        ];
        let seps = [",", "a", "aa", "ab", "aab", "abab", "aabaa", "zzzzzzzzzzzz"];
        // Oltre la parola di otto byte, e oltre la misura dei testi cercati corti.
        let long = "ab,".repeat(100) + &"x".repeat(200) + ",\u{e8}";
        let patterns = ["x".repeat(64), "x".repeat(65), "ab,".repeat(30)];
        let seps: Vec<&str> = seps
            .into_iter()
            .chain([",ab", "b,a", "\u{e8}", "x"])
            .chain(patterns.iter().map(String::as_str))
            .collect();
        for s in texts.into_iter().chain([long.as_str()]) {
            for &sep in &seps {
                let want: Vec<&[u8]> = s.split(sep).map(str::as_bytes).collect();
                assert_eq!(parts(s.as_bytes(), sep.as_bytes()), want, "{s:?} {sep:?}");
                let at: Vec<usize> = s.match_indices(sep).map(|m| m.0).collect();
                let mut got = Vec::new();
                each_match(s.as_bytes(), sep.as_bytes(), |i| {
                    got.push(i);
                    true
                });
                assert_eq!(got, at, "{s:?} {sep:?}");
            }
        }
    }
}
