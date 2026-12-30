//! Le parti di `native` che hanno istruzioni apposta nel processore. SSE2 c'è in ogni
//! x86-64; il resto si chiede al processore la prima volta. Ogni funzione fa quanto può
//! dall'inizio del testo e dice quanti byte ne ha letti: il resto, e tutto dove le
//! istruzioni mancano, lo fa chi chiama, con lo stesso risultato.
//! Nessuna di queste funzioni può andare in panic.

use crate::strings::Building;

/// Mescola i blocchi nello stato di SHA-256. Falso, e niente è cambiato, se il
/// processore non sa farlo.
pub fn sha256(state: &mut [u32; 8], blocks: &[[u8; 64]], keys: &[u32; 64]) -> bool {
    #[cfg(target_arch = "x86_64")]
    if is_x86_feature_detected!("sha") && is_x86_feature_detected!("sse4.1") {
        // SAFETY: le istruzioni ci sono.
        unsafe { x86::sha256(state, blocks, keys) };
        return true;
    }
    let _ = (state, blocks, keys);
    false
}

/// Continua `crc`, non ancora invertito, con i primi byte di `s`.
pub fn crc32(crc: &mut u32, s: &[u8]) -> usize {
    #[cfg(target_arch = "x86_64")]
    if s.len() >= 64 && is_x86_feature_detected!("pclmulqdq") && is_x86_feature_detected!("sse4.1")
    {
        // SAFETY: le istruzioni ci sono.
        return unsafe { x86::crc32(crc, s) };
    }
    let _ = (crc, s);
    0
}

/// Accoda a `out`, che ha già posto, le cifre dei primi byte di `s`.
pub fn hex_encode(s: &[u8], out: &mut Building) -> usize {
    #[cfg(target_arch = "x86_64")]
    return x86::hex_encode(s, out);
    #[cfg(not(target_arch = "x86_64"))]
    {
        let _ = (s, out);
        0
    }
}

/// Accoda a `out` i byte delle prime cifre di `s`, fermandosi prima di una sbagliata.
pub fn hex_decode(s: &[u8], out: &mut Building) -> usize {
    #[cfg(target_arch = "x86_64")]
    return x86::hex_decode(s, out);
    #[cfg(not(target_arch = "x86_64"))]
    {
        let _ = (s, out);
        0
    }
}

/// Accoda a `out` i primi byte di `s` in base64: ne legge un multiplo di 3.
pub fn base64_encode(s: &[u8], url: bool, out: &mut Building) -> usize {
    #[cfg(target_arch = "x86_64")]
    if is_x86_feature_detected!("ssse3") {
        // SAFETY: le istruzioni ci sono.
        return unsafe { x86::base64_encode(s, url, out) };
    }
    let _ = (s, url, out);
    0
}

/// Accoda a `out` i byte dei primi simboli di `s`, un multiplo di 4, fermandosi prima di
/// uno sbagliato.
pub fn base64_decode(s: &[u8], url: bool, out: &mut Building) -> usize {
    #[cfg(target_arch = "x86_64")]
    if is_x86_feature_detected!("ssse3") {
        // SAFETY: le istruzioni ci sono.
        return unsafe { x86::base64_decode(s, url, out) };
    }
    let _ = (s, url, out);
    0
}

/// Chiama `f` con la posizione di ogni `sep`, da 1 a 64 byte, come `each_match` di
/// `builtins`, 32 posizioni per volta. Dice da dove guardare ancora: tutte quelle prima
/// sono state viste. Se `f` ha reso falso è la fine del testo. `None` se non ha fatto
/// niente: il testo è corto, o mancano le istruzioni.
#[inline]
pub fn each_match(s: &[u8], sep: &[u8], f: impl FnMut(usize) -> bool) -> Option<usize> {
    #[cfg(target_arch = "x86_64")]
    if s.len() >= 128 && is_x86_feature_detected!("avx2") {
        // SAFETY: le istruzioni ci sono, e `sep` è più corto di `s`.
        return Some(unsafe { x86::each_match(s, sep, f) });
    }
    let _ = (s, sep, f);
    None
}

#[cfg(target_arch = "x86_64")]
mod x86 {
    use std::arch::x86_64::*;

    use crate::strings::Building;

    fn load<const N: usize>(from: &[u8; N]) -> __m128i {
        const { assert!(N >= 16) };
        // SAFETY: `from` ha almeno 16 byte.
        unsafe { _mm_loadu_si128(from.as_ptr().cast()) }
    }

    fn bytes(v: __m128i) -> [u8; 16] {
        // SAFETY: stessa misura, e ogni byte è valido.
        unsafe { std::mem::transmute(v) }
    }

    /// Come `super::each_match`. `sep` non è vuoto, e con 31 byte in più sta in `s`.
    #[target_feature(enable = "avx2")]
    pub unsafe fn each_match(s: &[u8], sep: &[u8], mut f: impl FnMut(usize) -> bool) -> usize {
        let m = sep.len();
        let (middle, last) = (m / 2, m - 1);
        // I candidati hanno al loro posto il primo byte, quello di mezzo e l'ultimo.
        let wanted = [sep[0], sep[middle], sep[last]].map(|b| _mm256_set1_epi8(b as i8));
        let near = |at: usize| {
            let equal = |by: usize, b: __m256i| {
                // SAFETY: chi chiama ha controllato che `at + last + 32` stia nel testo.
                let bytes = unsafe { _mm256_loadu_si256(s.as_ptr().add(at + by).cast()) };
                _mm256_cmpeq_epi8(bytes, b)
            };
            let first = equal(0, wanted[0]);
            if m == 1 {
                return first;
            }
            let ends = _mm256_and_si256(first, equal(last, wanted[2]));
            if m == 2 {
                return ends;
            }
            _mm256_and_si256(ends, equal(middle, wanted[1]))
        };
        let mut next = 0;
        let mut at = 0;
        while at + last + 64 <= s.len() {
            let (a, b) = (near(at), near(at + 32));
            let any = _mm256_or_si256(a, b);
            if _mm256_testz_si256(any, any) == 0 {
                let mut found = u64::from(_mm256_movemask_epi8(a) as u32)
                    | u64::from(_mm256_movemask_epi8(b) as u32) << 32;
                while found != 0 {
                    let i = at + found.trailing_zeros() as usize;
                    if i >= next && (m <= 3 || s[i..i + m] == *sep) {
                        if !f(i) {
                            return s.len();
                        }
                        next = i + m;
                    }
                    found &= found - 1;
                }
            }
            at += 64;
        }
        at
    }

    #[target_feature(enable = "sha,sse4.1,ssse3")]
    pub unsafe fn sha256(state: &mut [u32; 8], blocks: &[[u8; 64]], keys: &[u32; 64]) {
        let at = state.as_mut_ptr().cast::<__m128i>();
        // Le istruzioni vogliono lo stato nell'ordine ABEF e CDGH.
        let cdab = _mm_shuffle_epi32(_mm_loadu_si128(at), 0xB1);
        let efgh = _mm_shuffle_epi32(_mm_loadu_si128(at.add(1)), 0x1B);
        let mut abef = _mm_alignr_epi8(cdab, efgh, 8);
        let mut cdgh = _mm_blend_epi16(efgh, cdab, 0xF0);
        let swap = _mm_set_epi64x(0x0c0d_0e0f_0809_0a0b, 0x0405_0607_0001_0203);
        for block in blocks {
            let (abef_before, cdgh_before) = (abef, cdgh);
            let mut w = [_mm_setzero_si128(); 4];
            for (i, word) in w.iter_mut().enumerate() {
                *word = _mm_shuffle_epi8(
                    _mm_loadu_si128(block.as_ptr().cast::<__m128i>().add(i)),
                    swap,
                );
            }
            for (i, key) in keys.as_chunks::<4>().0.iter().enumerate() {
                let now = if i < 4 {
                    w[i]
                } else {
                    // Le sedici parole di prima, dalla più vecchia.
                    let [a, b, c, d] = [w[i % 4], w[(i + 1) % 4], w[(i + 2) % 4], w[(i + 3) % 4]];
                    let sum = _mm_add_epi32(_mm_sha256msg1_epu32(a, b), _mm_alignr_epi8(d, c, 4));
                    _mm_sha256msg2_epu32(sum, d)
                };
                w[i % 4] = now;
                let mixed = _mm_add_epi32(now, _mm_loadu_si128(key.as_ptr().cast()));
                cdgh = _mm_sha256rnds2_epu32(cdgh, abef, mixed);
                abef = _mm_sha256rnds2_epu32(abef, cdgh, _mm_shuffle_epi32(mixed, 0x0E));
            }
            abef = _mm_add_epi32(abef, abef_before);
            cdgh = _mm_add_epi32(cdgh, cdgh_before);
        }
        let feba = _mm_shuffle_epi32(abef, 0x1B);
        let dchg = _mm_shuffle_epi32(cdgh, 0xB1);
        _mm_storeu_si128(at, _mm_blend_epi16(feba, dchg, 0xF0));
        _mm_storeu_si128(at.add(1), _mm_alignr_epi8(dchg, feba, 8));
    }

    /// Prodotti senza riporto: «Fast CRC Computation for Generic Polynomials Using
    /// PCLMULQDQ» di Intel, con i bit rovesciati. Almeno 64 byte.
    #[target_feature(enable = "pclmulqdq,sse4.1")]
    pub unsafe fn crc32(crc: &mut u32, s: &[u8]) -> usize {
        let fold = |x: __m128i, k: __m128i, next: __m128i| {
            let low = _mm_clmulepi64_si128(x, k, 0x00);
            let high = _mm_clmulepi64_si128(x, k, 0x11);
            _mm_xor_si128(_mm_xor_si128(low, high), next)
        };
        let (chunks, rest) = s.as_chunks::<16>();
        let (lanes, singles) = chunks.as_chunks::<4>();
        let Some((first, lanes)) = lanes.split_first() else {
            return 0;
        };
        let mut x = first.map(|c| load(&c));
        x[0] = _mm_xor_si128(x[0], _mm_cvtsi32_si128(*crc as i32));
        let by_64 = _mm_set_epi64x(0x1_c6e4_1596, 0x1_5444_2bd4);
        for lane in lanes {
            for (x, c) in x.iter_mut().zip(lane) {
                *x = fold(*x, by_64, load(c));
            }
        }
        let by_16 = _mm_set_epi64x(0x0_ccaa_009e, 0x1_7519_97d0);
        let [a, b, c, d] = x;
        let mut x = fold(fold(fold(a, by_16, b), by_16, c), by_16, d);
        for c in singles {
            x = fold(x, by_16, load(c));
        }
        // Da 128 bit a 64, e a 32 con la riduzione di Barrett.
        let low = _mm_set_epi32(0, -1, 0, -1);
        let x = _mm_xor_si128(_mm_srli_si128(x, 8), _mm_clmulepi64_si128(x, by_16, 0x10));
        let k = _mm_set_epi64x(0, 0x1_63cd_6124);
        let x = _mm_xor_si128(
            _mm_srli_si128(x, 4),
            _mm_clmulepi64_si128(_mm_and_si128(x, low), k, 0x00),
        );
        let poly = _mm_set_epi64x(0x1_f701_1641, 0x1_db71_0641);
        let q = _mm_clmulepi64_si128(_mm_and_si128(x, low), poly, 0x10);
        let q = _mm_clmulepi64_si128(_mm_and_si128(q, low), poly, 0x00);
        *crc = _mm_extract_epi32(_mm_xor_si128(x, q), 1) as u32;
        s.len() - rest.len()
    }

    pub fn hex_encode(s: &[u8], out: &mut Building) -> usize {
        let (chunks, rest) = s.as_chunks::<16>();
        for chunk in chunks {
            // SAFETY: SSE2 c'è sempre.
            let both = unsafe {
                let x = load(chunk);
                let low = _mm_set1_epi8(15);
                let high = _mm_and_si128(_mm_srli_epi16(x, 4), low);
                let digit = |v: __m128i| {
                    let letter = _mm_cmpgt_epi8(v, _mm_set1_epi8(9));
                    let more = _mm_and_si128(letter, _mm_set1_epi8((b'a' - b'0' - 10) as i8));
                    _mm_add_epi8(_mm_add_epi8(v, _mm_set1_epi8(b'0' as i8)), more)
                };
                let (high, low) = (digit(high), digit(_mm_and_si128(x, low)));
                [_mm_unpacklo_epi8(high, low), _mm_unpackhi_epi8(high, low)]
            };
            for v in both {
                out.put(&bytes(v));
            }
        }
        s.len() - rest.len()
    }

    /// Tutti uno nei byte da `low` a `high`, compresi, che sono ASCII.
    fn within(x: __m128i, low: u8, high: u8) -> __m128i {
        // SAFETY: SSE2 c'è sempre. I byte oltre 127 sono negativi, quindi fuori.
        unsafe {
            _mm_and_si128(
                _mm_cmpgt_epi8(x, _mm_set1_epi8(low as i8 - 1)),
                _mm_cmplt_epi8(x, _mm_set1_epi8(high as i8 + 1)),
            )
        }
    }

    /// Il valore di ogni simbolo: per ogni intervallo (primo, ultimo, valore del primo).
    /// `None` se un byte non sta in nessuno.
    fn decoded<const N: usize>(x: __m128i, ranges: [(u8, u8, u8); N]) -> Option<__m128i> {
        // SAFETY: SSE2 c'è sempre.
        unsafe {
            let (mut any, mut shift) = (_mm_setzero_si128(), _mm_setzero_si128());
            for (low, high, value) in ranges {
                let inside = within(x, low, high);
                let by = _mm_set1_epi8(value.wrapping_sub(low) as i8);
                any = _mm_or_si128(any, inside);
                shift = _mm_or_si128(shift, _mm_and_si128(inside, by));
            }
            (_mm_movemask_epi8(any) == 0xFFFF).then(|| _mm_add_epi8(x, shift))
        }
    }

    pub fn hex_decode(s: &[u8], out: &mut Building) -> usize {
        for (i, chunk) in s.as_chunks::<16>().0.iter().enumerate() {
            let ranges = [(b'0', b'9', 0), (b'a', b'f', 10), (b'A', b'F', 10)];
            let Some(v) = decoded(load(chunk), ranges) else {
                return 16 * i;
            };
            // SAFETY: SSE2 c'è sempre.
            let packed = unsafe {
                let pairs = _mm_or_si128(_mm_slli_epi16(v, 4), _mm_srli_epi16(v, 8));
                let pairs = _mm_and_si128(pairs, _mm_set1_epi16(0xFF));
                bytes(_mm_packus_epi16(pairs, pairs))
            };
            out.put(&packed[..8]);
        }
        s.len() / 16 * 16
    }

    /// W. Muła e D. Lemire, «Faster Base64 Encoding and Decoding using AVX2 Instructions».
    #[target_feature(enable = "ssse3")]
    pub unsafe fn base64_encode(s: &[u8], url: bool, out: &mut Building) -> usize {
        let spread = _mm_set_epi8(10, 11, 9, 10, 7, 8, 6, 7, 4, 5, 3, 4, 1, 2, 0, 1);
        let (plus, slash) = if url { (b'-', b'_') } else { (b'+', b'/') };
        let digit = b'0'.wrapping_sub(52) as i8;
        #[rustfmt::skip]
        let shifts = _mm_setr_epi8(
            (b'a' - 26) as i8, digit, digit, digit, digit, digit, digit, digit, digit, digit, digit,
            plus.wrapping_sub(62) as i8, slash.wrapping_sub(63) as i8, b'A' as i8, 0, 0,
        );
        let mut at = 0;
        while let Some(chunk) = s[at..].first_chunk::<16>() {
            let x = _mm_shuffle_epi8(load(chunk), spread);
            let a = _mm_and_si128(x, _mm_set1_epi32(0x0fc0_fc00));
            let a = _mm_mulhi_epu16(a, _mm_set1_epi32(0x0400_0040));
            let b = _mm_and_si128(x, _mm_set1_epi32(0x003f_03f0));
            let b = _mm_mullo_epi16(b, _mm_set1_epi32(0x0100_0010));
            let v = _mm_or_si128(a, b);
            // 13 per le maiuscole, 0 per le minuscole, poi uno per ogni valore da 52.
            let upper = _mm_cmpgt_epi8(_mm_set1_epi8(26), v);
            let kind = _mm_subs_epu8(v, _mm_set1_epi8(51));
            let kind = _mm_or_si128(kind, _mm_and_si128(upper, _mm_set1_epi8(13)));
            let text = _mm_add_epi8(_mm_shuffle_epi8(shifts, kind), v);
            out.put(&bytes(text));
            at += 12;
        }
        at
    }

    #[target_feature(enable = "ssse3")]
    pub unsafe fn base64_decode(s: &[u8], url: bool, out: &mut Building) -> usize {
        let (plus, slash) = if url { (b'-', b'_') } else { (b'+', b'/') };
        #[rustfmt::skip]
        let ranges = [
            (b'A', b'Z', 0), (b'a', b'z', 26), (b'0', b'9', 52), (plus, plus, 62), (slash, slash, 63),
        ];
        let order = _mm_setr_epi8(2, 1, 0, 6, 5, 4, 10, 9, 8, 14, 13, 12, -1, -1, -1, -1);
        for (i, chunk) in s.as_chunks::<16>().0.iter().enumerate() {
            let Some(v) = decoded(load(chunk), ranges) else {
                return 16 * i;
            };
            let pairs = _mm_maddubs_epi16(v, _mm_set1_epi32(0x0140_0140));
            let words = _mm_madd_epi16(pairs, _mm_set1_epi32(0x0001_1000));
            out.put(&bytes(_mm_shuffle_epi8(words, order))[..12]);
        }
        s.len() / 16 * 16
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Numeri a caso, sempre gli stessi.
    fn random_bytes(n: usize) -> Vec<u8> {
        let mut x = 0x9E37_79B9_7F4A_7C15u64;
        (0..n)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                x as u8
            })
            .collect()
    }

    /// Quanti byte ha letto `f`, e quelli che ha scritto.
    fn run(f: impl FnOnce(&mut Building) -> usize) -> (usize, Vec<u8>) {
        let mut out = Building::new(1000).unwrap();
        (f(&mut out), out.written().to_vec())
    }

    #[test]
    fn crc32_like_bit_by_bit() {
        let all = random_bytes(700);
        for from in 0..20 {
            for len in 0..600 {
                let s = &all[from..from + len];
                let slow = |crc: u32, s: &[u8]| {
                    s.iter().fold(crc, |crc, &b| {
                        (0..8).fold(crc ^ u32::from(b), |v, _| {
                            (v >> 1) ^ (0xedb8_8320 * (v & 1))
                        })
                    })
                };
                let start = len as u32 * 0x0101_0101;
                let mut crc = start;
                let done = crc32(&mut crc, s);
                assert_eq!(slow(crc, &s[done..]), slow(start, s), "{from} {len}");
            }
        }
    }

    #[test]
    fn hex_and_base64_go_and_come_back() {
        const HEX: &[u8] = b"0123456789abcdef";
        let all = random_bytes(400);
        for len in 0..200 {
            let s = &all[len..][..len];
            let (done, text) = run(|out| hex_encode(s, out));
            let want: Vec<u8> = s[..done]
                .iter()
                .flat_map(|b| [HEX[usize::from(b >> 4)], HEX[usize::from(b & 15)]])
                .collect();
            assert_eq!(text, want);
            for text in [text.clone(), text.to_ascii_uppercase()] {
                let (read, back) = run(|out| hex_decode(&text, out));
                assert!(read + 16 > text.len() && back == s[..read / 2]);
            }
            for url in [false, true] {
                let (done, text) = run(|out| base64_encode(s, url, out));
                assert_eq!(done / 3 * 4, text.len());
                let (read, back) = run(|out| base64_decode(&text, url, out));
                assert!(back == s[..read / 4 * 3]);
            }
        }
    }

    #[test]
    fn a_wrong_symbol_stops_its_block() {
        for wrong in 0..=255u8 {
            for at in 0..48 {
                let mut text = [b'7'; 48];
                text[at] = wrong;
                let stop = |good: bool| if good { 48 } else { at / 16 * 16 };
                let (read, out) = run(|out| hex_decode(&text, out));
                assert!(read == stop(wrong.is_ascii_hexdigit()) || read == 0);
                assert_eq!(out.len(), read / 2);
                for url in [false, true] {
                    let extra = if url { b"-_" } else { b"+/" };
                    let good = wrong.is_ascii_alphanumeric() || extra.contains(&wrong);
                    let (read, out) = run(|out| base64_decode(&text, url, out));
                    assert!(read == stop(good) || read == 0, "{wrong} {at} {url}");
                    assert_eq!(out.len(), read / 4 * 3);
                }
            }
        }
    }
}
