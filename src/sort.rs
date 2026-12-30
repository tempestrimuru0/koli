//! `sort`: gli stessi risultati di `sort_unstable`, con strade più corte per gli
//! array piccoli, gli interi in un intervallo stretto e i testi.
//! Nessuna di queste funzioni può andare in panic.

use crate::strings::{bytes, Str};

/// Fino a questa lunghezza una rete di confronti costa meno di un ordinamento con salti.
const SMALL: usize = 32;

/// Le coppie della rete di Batcher per `n` elementi: quella per 32 senza i confronti con
/// i posti che non ci sono, come se lì ci fossero numeri più grandi di tutti. Ritorna
/// quante sono, e scrive in `out` quelle che ci stanno, da `at`.
const fn network(n: usize, out: &mut [[u8; 2]], at: usize) -> usize {
    let mut count = 0;
    let mut p = 1;
    while p < SMALL {
        let mut k = p;
        while k >= 1 {
            let mut j = k % p;
            while j + k < SMALL {
                let mut i = 0;
                while i < k && i + j + k < SMALL {
                    let (a, b) = (i + j, i + j + k);
                    if a / (2 * p) == b / (2 * p) && b < n {
                        if at + count < out.len() {
                            out[at + count] = [a as u8, b as u8];
                        }
                        count += 1;
                    }
                    i += 1;
                }
                j += 2 * k;
            }
            k /= 2;
        }
        p *= 2;
    }
    count
}

/// Dove cominciano in `PAIRS` le coppie per ogni lunghezza.
const STARTS: [u16; SMALL + 2] = {
    let mut starts = [0; SMALL + 2];
    let mut n = 0;
    while n <= SMALL {
        starts[n + 1] = starts[n] + network(n, &mut [], 0) as u16;
        n += 1;
    }
    starts
};

static PAIRS: [[u8; 2]; STARTS[SMALL + 1] as usize] = {
    let mut pairs = [[0; 2]; STARTS[SMALL + 1] as usize];
    let mut n = 0;
    while n <= SMALL {
        network(n, &mut pairs, STARTS[n] as usize);
        n += 1;
    }
    pairs
};

/// Al più `SMALL` elementi, senza salti che dipendono dai valori.
fn few(a: &mut [i64]) {
    let n = a.len();
    // Tutti i confronti e un salto solo: chi è già in ordine resta com'è.
    if a.windows(2).fold(true, |ok, w| ok & (w[0] <= w[1])) {
        return;
    }
    for &[i, j] in &PAIRS[usize::from(STARTS[n])..usize::from(STARTS[n + 1])] {
        let (i, j) = (usize::from(i), usize::from(j));
        // SAFETY: le coppie per `n` elementi sono di posti minori di `n`.
        unsafe {
            let (x, y) = (*a.get_unchecked(i), *a.get_unchecked(j));
            *a.get_unchecked_mut(i) = x.min(y);
            *a.get_unchecked_mut(j) = x.max(y);
        }
    }
}

/// I bit di una cifra, e quelli di una larga: i posti dove scrivere sono già troppi per
/// la cache, e conviene solo se toglie un giro su tre. Con pochi elementi azzerare i
/// conteggi delle larghe costa troppo.
const DIGIT: u32 = 8;
const WIDE: u32 = 11;
const WIDE_FROM: usize = 1 << 12;
/// Oltre, il secondo array peserebbe troppo sulla memoria.
const MOST: usize = 1 << 25;

/// In ordine crescente.
pub fn ints(a: &mut [i64]) {
    let n = a.len();
    if n <= SMALL {
        return few(a);
    }
    if a.is_sorted() {
        return;
    }
    if !(256..=MOST).contains(&n) || !by_digits(a) {
        a.sort_unstable();
    }
}

/// Il minimo, e quanti bit bastano per la distanza di ogni valore da lui.
fn range(a: &[i64]) -> (i64, u32) {
    let (low, high) = a
        .iter()
        .fold((i64::MAX, i64::MIN), |(l, h), &x| (l.min(x), h.max(x)));
    let span = high.wrapping_sub(low) as u64;
    (low, u64::BITS - span.leading_zeros())
}

/// Dalla cifra più bassa alla più alta, ogni volta in ordine stabile, le sole cifre che
/// distinguono i valori fra il minimo e il massimo. Falso, e niente è cambiato, se sono
/// troppe per convenire o manca la memoria.
fn by_digits(a: &mut [i64]) -> bool {
    let n = a.len();
    let (low, bits) = range(a);
    if bits <= DIGIT {
        by_counting(a, low);
        return true;
    }
    let mut passes = bits.div_ceil(DIGIT);
    // Due giri invece di tre, e il secondo finisce in `a`.
    if passes == 3 && n >= WIDE_FROM && bits <= 2 * WIDE {
        passes = 2;
    }
    if passes > most_passes(n) {
        return false;
    }
    let digit = bits.div_ceil(passes);
    let values = 1usize << digit;
    let mut other: Vec<i64> = Vec::new();
    let mut counts: Vec<u32> = Vec::new();
    if other.try_reserve_exact(n).is_err()
        || counts.try_reserve_exact(passes as usize * values).is_err()
    {
        return false;
    }
    counts.resize(passes as usize * values, 0);
    for &x in a.iter() {
        let mut key = x.wrapping_sub(low) as u64;
        for count in counts.chunks_exact_mut(values) {
            count[key as usize & (values - 1)] += 1;
            key >>= digit;
        }
    }
    let mut from = a.as_mut_ptr();
    let mut to = other.as_mut_ptr();
    for (pass, count) in counts.chunks_exact_mut(values).enumerate() {
        let shift = pass as u32 * digit;
        let mut at = 0;
        for c in count.iter_mut() {
            (*c, at) = (at, at + *c);
        }
        // SAFETY: `from` ha `n` valori e `to` spazio per altrettanti, senza sovrapporsi. I
        // posti di ogni cifra cominciano dopo quelli delle cifre minori, e i conteggi
        // sono degli stessi valori: ognuno va in un posto suo, minore di `n`.
        unsafe {
            for i in 0..n {
                let x = *from.add(i);
                let value = (x.wrapping_sub(low) as u64 >> shift) as usize & (values - 1);
                let at = count.get_unchecked_mut(value);
                *to.add(*at as usize) = x;
                *at += 1;
            }
        }
        std::mem::swap(&mut from, &mut to);
    }
    if passes % 2 == 1 {
        // SAFETY: dopo un numero dispari di giri i valori sono tutti in `other`.
        unsafe { std::ptr::copy_nonoverlapping(from, to, n) };
    }
    true
}

/// Pochi valori diversi, da `low` in su: basta contarli e riscriverli.
fn by_counting(a: &mut [i64], low: i64) {
    let mut counts = [0usize; 1 << DIGIT];
    for &x in a.iter() {
        counts[x.wrapping_sub(low) as usize % (1 << DIGIT)] += 1;
    }
    let mut rest = a;
    for (value, &count) in counts.iter().enumerate() {
        let (same, after) = rest.split_at_mut(count);
        same.fill(low.wrapping_add(value as i64));
        rest = after;
    }
}

/// Quanti giri costano meno dei confronti, che crescono con il logaritmo di `n`.
fn most_passes(n: usize) -> u32 {
    (n.ilog2() / 2).min(4)
}

/// Un testo con i suoi byte da un certo punto in poi: i primi sette e, nel più basso,
/// quanti ne restano, con 8 per «di più». Due chiavi uguali che non dicono «di più»
/// sono di due testi uguali.
#[derive(Clone, Copy)]
struct Keyed {
    key: u64,
    text: Str,
}

const STEP: usize = 7;
const MORE: u64 = 8;

/// Oltre questo inizio in comune si confronta il resto per intero.
const DEEPEST: usize = 9 * STEP;

/// La chiave dei byte di `text` da `depth`, che non ne supera la lunghezza.
///
/// # Safety
/// `text` è viva.
unsafe fn key(text: &Str, depth: usize) -> u64 {
    let rest = &bytes(text)[depth..];
    let word = match rest.first_chunk::<8>() {
        Some(word) => u64::from_be_bytes(*word),
        None => rest
            .iter()
            .zip([56, 48, 40, 32, 24, 16, 8])
            .fold(0, |word, (&b, shift)| word | u64::from(b) << shift),
    };
    word & !0xFF | (rest.len() as u64).min(MORE)
}

/// Nell'ordine dei loro byte.
///
/// # Safety
/// Gli elementi sono stringhe vive.
pub unsafe fn texts(a: &mut [Str]) {
    if a.iter().all(|s| s.is_small()) {
        // I byte, zeri e la lunghezza: letti come un numero solo sono già in ordine.
        // SAFETY: `Str` sono 16 byte qualsiasi; l'allineamento lo dà `unaligned`.
        let words = std::slice::from_raw_parts_mut(a.as_mut_ptr().cast::<[u8; 16]>(), a.len());
        words.sort_unstable_by_key(|w| u128::from_be_bytes(*w));
        return;
    }
    let mut keyed: Vec<Keyed> = Vec::new();
    if a.len() <= 20 || a.len() > MOST / 4 || keyed.try_reserve_exact(a.len()).is_err() {
        a.sort_unstable_by(|a, b| bytes(a).cmp(bytes(b)));
        return;
    }
    keyed.extend(a.iter().map(|&text| Keyed { key: 0, text }));
    from_depth(&mut keyed, 0);
    for (to, from) in a.iter_mut().zip(&keyed) {
        *to = from.text;
    }
}

/// Ordina testi uguali fino a `depth`.
///
/// # Safety
/// Come `texts`, e nessuno è più corto di `depth`.
unsafe fn from_depth(a: &mut [Keyed], depth: usize) {
    if depth > DEEPEST || a.len() < 8 {
        a.sort_unstable_by(|a, b| bytes(&a.text)[depth..].cmp(&bytes(&b.text)[depth..]));
        return;
    }
    for x in a.iter_mut() {
        x.key = key(&x.text, depth);
    }
    a.sort_unstable_by_key(|x| x.key);
    for same in a.chunk_by_mut(|x, y| x.key == y.key) {
        if same.len() > 1 && same[0].key & 0xFF == MORE {
            from_depth(same, depth + STEP);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::strings::from_parts;

    /// Numeri a caso, sempre gli stessi.
    fn random() -> impl FnMut() -> u64 {
        let mut x = 0x9E37_79B9_7F4A_7C15u64;
        move || {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x
        }
    }

    #[test]
    fn networks_sort_every_order_of_zeros_and_ones() {
        // Una rete che ordina ogni fila di zeri e uni ordina tutto.
        for n in 0..=16usize {
            for bits in 0..1u32 << n {
                let mut a: Vec<i64> = (0..n).map(|i| i64::from(bits >> i & 1)).collect();
                few(&mut a);
                assert!(a.is_sorted(), "{n} {bits:b}");
            }
        }
    }

    #[test]
    fn ints_like_rust() {
        let mut next = random();
        for round in 0..6000usize {
            let n = match round % 3 {
                0 => round % 40,
                1 => 200 + round % 400,
                _ => round * 2,
            };
            let kind = round / 3 % 7;
            let mut a: Vec<i64> = (0..n)
                .map(|i| match kind {
                    0 => next() as i64,
                    1 => (next() % 10) as i64 - 5,
                    2 => i as i64 + i64::from(next().is_multiple_of(50)) * 1000,
                    3 => n as i64 - i as i64,
                    4 => [i64::MIN, i64::MAX, 0, -1][(next() % 4) as usize],
                    5 => (next() >> (next() % 64)) as i64,
                    _ => i64::MIN + (next() % 70000) as i64,
                })
                .collect();
            let mut want = a.clone();
            want.sort_unstable();
            ints(&mut a);
            assert!(a == want, "{n} {kind}");
        }
    }

    #[test]
    fn texts_like_rust() {
        let mut next = random();
        for round in 0..3000usize {
            let n = if round % 10 == 0 { 600 } else { round % 60 };
            let longest = [3, 9, 15, 40, 120][round % 5];
            let letters = 1 + round as u64 % 3;
            let shared = vec![b'x'; if round % 7 == 0 { round % 90 } else { 0 }];
            let all: Vec<Vec<u8>> = (0..n)
                .map(|_| {
                    let mut text = shared.clone();
                    // Anche il byte zero, che nelle corte segue il testo.
                    text.extend((0..next() % longest).map(|_| match next() % (letters + 1) {
                        0 => 0,
                        1 => 0xFF,
                        c => c as u8,
                    }));
                    text
                })
                .collect();
            let mut want = all.clone();
            want.sort_unstable();
            let mut a: Vec<Str> = all.iter().map(|t| from_parts(&[t], 0)).collect();
            // SAFETY: le stringhe vivono fino alla fine del processo.
            unsafe {
                texts(&mut a);
                assert!(a.iter().map(|s| bytes(s)).eq(want.iter().map(|t| &t[..])));
            }
        }
    }
}
