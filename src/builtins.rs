//! Le funzioni di libreria su array e testi chiamate dal codice generato.
//! Nessuna di queste può andare in panic.

use std::io::{IsTerminal, Write};

use crate::runtime::{self, koli_trap, T_INDEX, T_PANIC};
use crate::strings::{bytes, from_parts, parse_f64, parse_i64, Str};

/// Come sono fatti gli elementi di un array, o un valore di `print`.
pub const I64: i64 = 0;
pub const F64: i64 = 1;
pub const STR: i64 = 2;
pub const BOOL: i64 = 3;

/// Le posizioni di `sep` in `s`, da sinistra e senza sovrapposizioni, in tempo
/// lineare (Knuth, Morris e Pratt): ritorna le parti fra una e l'altra.
fn parts<'a>(s: &'a [u8], sep: &[u8]) -> Vec<&'a [u8]> {
    // `back[i]`: il più lungo bordo proprio di `sep[..=i]`.
    let mut back = vec![0; sep.len()];
    let mut k = 0;
    for i in 1..sep.len() {
        while k > 0 && sep[i] != sep[k] {
            k = back[k - 1];
        }
        k += usize::from(sep[i] == sep[k]);
        back[i] = k;
    }
    let mut out = Vec::new();
    let (mut start, mut k) = (0, 0);
    for (i, &b) in s.iter().enumerate() {
        while k > 0 && b != sep[k] {
            k = back[k - 1];
        }
        k += usize::from(b == sep[k]);
        if k == sep.len() {
            out.push(&s[start..i + 1 - k]);
            start = i + 1;
            k = 0;
        }
    }
    out.push(&s[start..]);
    out
}

/// Un array nuovo con le parti come stringhe, la cui lunghezza va in `len`.
///
/// # Safety
/// `len` è scrivibile.
unsafe fn array_of(parts: &[&[u8]], len: *mut i64, pos: i64) -> *mut u8 {
    let count = parts.len() as i64;
    let data = runtime::koli_new(count, std::mem::size_of::<Str>() as i64, pos);
    for (i, part) in parts.iter().enumerate() {
        data.cast::<Str>().add(i).write(from_parts(&[part], pos));
    }
    len.write(count);
    data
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
        koli_trap(T_INDEX, pos);
    }
    array_of(&parts(bytes(&Str { word, tail }), sep), len, pos)
}

/// Ordine crescente; per `f64` quello totale di IEEE, per `str` quello dei byte.
///
/// # Safety
/// `data` ha `len` elementi del tipo `kind`.
pub unsafe extern "C" fn koli_sort(data: *mut u8, len: i64, kind: i64) {
    let len = len as usize;
    // Elementi uguali sono indistinguibili: l'ordinamento può non essere stabile.
    match kind {
        I64 => std::slice::from_raw_parts_mut(data.cast::<i64>(), len).sort_unstable(),
        // Ogni NaN va in fondo, qualunque sia il segno: che il ciclo vettoriale
        // e quello normale ne diano di segno diverso non si può osservare.
        F64 => sort_floats(std::slice::from_raw_parts_mut(data.cast::<f64>(), len)),
        _ => std::slice::from_raw_parts_mut(data.cast::<Str>(), len)
            .sort_unstable_by(|a, b| bytes(a).cmp(bytes(b))),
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
    keys.sort_unstable();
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
    let list = std::slice::from_raw_parts(list, 3 * n as usize);
    let mut line = Vec::new();
    for &[kind, value, tail] in list.as_chunks::<3>().0 {
        // Scrivere in un `Vec` non fallisce.
        let _ = match kind {
            I64 => write!(line, "{value}"),
            F64 => write!(line, "{:?}", f64::from_bits(value as u64)),
            BOOL => write!(line, "{}", value != 0),
            _ => line.write_all(bytes(&Str { word: value, tail })),
        };
    }
    line.push(b'\n');
    let mut out = std::io::stdout().lock();
    if out.is_terminal() {
        let _ = out.write_all(String::from_utf8_lossy(&line).as_bytes());
    } else {
        let _ = out.write_all(&line);
    }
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
fn blank(b: &u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\r' | b'\n')
}

/// I pezzi di `s` separati da spazi, tab e `\r`, senza pezzi vuoti.
///
/// # Safety
/// Le parole sono di una stringa viva; `len` è scrivibile.
pub unsafe extern "C" fn koli_fields(word: i64, tail: i64, len: *mut i64, pos: i64) -> *mut u8 {
    let s = Str { word, tail };
    let parts: Vec<&[u8]> = bytes(&s).split(blank).filter(|p| !p.is_empty()).collect();
    array_of(&parts, len, pos)
}

/// `s` senza spazi, tab, `\r` e a capo in testa e in coda.
///
/// # Safety
/// Le parole sono di una stringa viva, `out` è scrivibile.
pub unsafe extern "C" fn koli_trim(word: i64, tail: i64, pos: i64, out: *mut Str) {
    let s = Str { word, tail };
    let all = bytes(&s);
    let from = all.iter().position(|b| !blank(b)).unwrap_or(all.len());
    let to = all.iter().rposition(|b| !blank(b)).map_or(from, |i| i + 1);
    out.write(from_parts(&[&all[from..to]], pos));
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
        Err(_) => koli_trap(T_INDEX, pos),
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
    let mut text = Vec::new();
    for i in 0..len as usize {
        if i > 0 {
            text.extend_from_slice(sep);
        }
        let word = || data.cast::<i64>().add(i).read();
        // Scrivere in un `Vec` non fallisce.
        let _ = match kind {
            BOOL => write!(text, "{}", data.add(i).read() != 0),
            I64 => write!(text, "{}", word()),
            F64 => write!(text, "{:?}", f64::from_bits(word() as u64)),
            _ => text.write_all(bytes(&*data.cast::<Str>().add(i))),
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
    // Finestra per finestra costa fino a |s| * |sub|: oltre questa misura si usa
    // la ricerca lineare di `split`.
    if sub.len() > 64 {
        let found = parts(s, sub);
        return if found.len() > 1 {
            found[0].len() as i64
        } else {
            -1
        };
    }
    s.windows(sub.len())
        .position(|w| w == sub)
        .map_or(-1, |i| i as i64)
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
    let _ = std::io::stdout().flush();
    let mut line = b"error: ".to_vec();
    line.extend_from_slice(bytes(&s));
    line.push(b'\n');
    let _ = std::io::stderr().write_all(&line);
    std::process::exit(1)
}

#[cfg(test)]
mod tests {
    use super::*;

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
        for s in texts {
            for sep in seps {
                let want: Vec<&[u8]> = s.split(sep).map(str::as_bytes).collect();
                assert_eq!(parts(s.as_bytes(), sep.as_bytes()), want, "{s:?} {sep:?}");
            }
        }
    }
}
