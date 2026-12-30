//! Le funzioni di `extern "koli"`: ciò che le librerie incluse chiedono al
//! sistema. Passano da `koli_extern` come quelle di una libreria dinamica; le
//! matematiche no, vanno dirette a `koli_math`.
//! Nessuna di queste può andare in panic.
//!
//! Le dichiarazioni ammesse (`check` le controlla contro `FUNCTIONS` e `MATH`):
//!
//! ```koli
//! fn read_file(path: str) -> str!
//! fn write_file(path: str, data: str) -> !
//! fn append_file(path: str, data: str) -> !
//! fn exists(path: str) -> bool
//! fn remove_file(path: str) -> !
//! fn make_dir(path: str) -> !          // anche le cartelle che mancano sopra
//! fn list_dir(path: str) -> [str]!     // i nomi, in ordine
//! fn args() -> [str]
//! fn env_var(name: str) -> str?        // `var` è una parola riservata
//! fn exit(code: i64)
//! fn now_ms() -> i64                   // dal 1970
//! fn ticks_ns() -> i64                 // orologio che non torna indietro
//! fn sleep_ms(ms: i64)
//! fn read_line() -> str?               // senza l'a capo; `none` alla fine
//! fn eprint(text: str)                 // con l'a capo, su stderr
//! fn native_replace(s: str, from: str, to: str) -> str   // per `text`, `base64`,
//! fn native_count(s: str, part: str) -> i64              // `hex`, `hash` e `map`:
//! fn native_upper(s: str) -> str     // e native_lower       fanno il lavoro intero,
//! fn native_base64_encode(s: str, url: bool) -> str      // e si possono chiamare
//! fn native_base64_decode(s: str, url: bool) -> str!     // in un `par for`
//! fn native_hex_encode(s: str) -> str
//! fn native_hex_decode(s: str) -> str!
//! fn native_sha256(s: str) -> str      // i 32 byte
//! fn native_crc32(s: str) -> i64
//! fn native_seed() -> i64
//! fn native_hash(s: str, seed: i64) -> i64   // va diretta a `koli_hash`
//! fn sin(x: f64) -> f64                // cos tan asin acos atan exp ln log10
//! fn atan2(y: f64, x: f64) -> f64      // log2 floor ceil round trunc; e pow
//! ```

use std::cell::RefCell;
use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::io::{Read, Write};
use std::sync::OnceLock;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use crate::builtins::each_match;
use crate::foreign::{KoliValue, Value, BOOL, I64};
use crate::hardware;
use crate::runtime::{self, koli_trap, T_LENGTH};
use crate::strings::{from_parts, koli_hash, koli_release, piece, Building, Str};

/// I nomi delle funzioni matematiche; il posto è il numero dell'operazione.
const MATH: [&str; 16] = [
    "sin", "cos", "tan", "asin", "acos", "atan", "atan2", "exp", "ln", "log10", "log2", "pow",
    "floor", "ceil", "round", "trunc",
];

/// Il numero di una funzione matematica.
pub fn math_op(name: &str) -> Option<usize> {
    MATH.iter().position(|&m| m == name)
}

pub type Native = fn(&[KoliValue]) -> Value;

/// Quelle che non toccano niente fuori dai loro argomenti, o solo il caso: le librerie
/// incluse le chiamano anche dentro un `par for`.
const PURE: [&str; 12] = [
    "native_replace",
    "native_count",
    "native_upper",
    "native_lower",
    "native_base64_encode",
    "native_base64_decode",
    "native_hex_encode",
    "native_hex_decode",
    "native_sha256",
    "native_crc32",
    "native_seed",
    "native_hash",
];

/// Vero per le matematiche e per quelle di `PURE`.
pub fn pure(name: &str) -> bool {
    math_op(name).is_some() || PURE.contains(&name)
}

/// Nome, firma come in una dichiarazione (vedi `check::ffi_code`) e funzione.
const FUNCTIONS: [(&str, &str, Native); 27] = [
    ("read_file", "4>!4", read_file),
    ("write_file", "44>!", write_file),
    ("append_file", "44>!", append_file),
    ("exists", "4>3", exists),
    ("remove_file", "4>!", remove_file),
    ("make_dir", "4>!", make_dir),
    ("list_dir", "4>!7", list_dir),
    ("args", ">7", args),
    ("env_var", "4>?4", env_var),
    ("exit", "1>", exit),
    ("now_ms", ">1", now_ms),
    ("ticks_ns", ">1", ticks_ns),
    ("sleep_ms", "1>", sleep_ms),
    ("read_line", ">?4", read_line),
    ("eprint", "4>", eprint),
    ("native_replace", "444>4", replace),
    ("native_count", "44>1", count),
    ("native_upper", "4>4", upper),
    ("native_lower", "4>4", lower),
    ("native_base64_encode", "43>4", base64_encode),
    ("native_base64_decode", "43>!4", base64_decode),
    ("native_hex_encode", "4>4", hex_encode),
    ("native_hex_decode", "4>!4", hex_decode),
    ("native_sha256", "4>4", sha256),
    ("native_crc32", "4>1", crc32),
    ("native_seed", ">1", seed),
    ("native_hash", "41>1", hash),
];

/// La firma che una dichiarazione di `name` deve avere.
pub fn signature(name: &str) -> Option<&'static str> {
    match math_op(name) {
        Some(op) => Some(if matches!(MATH[op], "atan2" | "pow") {
            "22>2"
        } else {
            "2>2"
        }),
        None => FUNCTIONS.iter().find(|f| f.0 == name).map(|f| f.1),
    }
}

pub fn function(name: &str) -> Option<Native> {
    FUNCTIONS.iter().find(|f| f.0 == name).map(|f| f.2)
}

pub extern "C" fn koli_math(op: i64, x: f64, y: f64) -> f64 {
    match op {
        0 => x.sin(),
        1 => x.cos(),
        2 => x.tan(),
        3 => x.asin(),
        4 => x.acos(),
        5 => x.atan(),
        6 => x.atan2(y),
        7 => x.exp(),
        8 => x.ln(),
        9 => x.log10(),
        10 => x.log2(),
        11 => x.powf(y),
        12 => x.floor(),
        13 => x.ceil(),
        14 => x.round(),
        _ => x.trunc(),
    }
}

/// I byte di un argomento `str`.
fn bytes(v: &KoliValue) -> &[u8] {
    if v.b == 0 {
        return &[];
    }
    // SAFETY: gli argomenti li ha preparati `foreign`, da stringhe vive fino al
    // ritorno.
    unsafe { std::slice::from_raw_parts(v.a as usize as *const u8, v.b as usize) }
}

/// Il risultato di un'operazione che può fallire.
fn done(result: Result<Value, String>) -> Value {
    result.unwrap_or_else(|e| Value::Fail(e.into_bytes()))
}

/// Il percorso in `v`, e l'operazione su di lui.
fn on_path(v: &KoliValue, what: &str, f: impl FnOnce(&str) -> std::io::Result<Value>) -> Value {
    // Il file può essere quello dove va lo standard output.
    runtime::flush();
    done(match std::str::from_utf8(bytes(v)) {
        Ok(path) => f(path).map_err(|e| format!("cannot {what} {path}: {e}")),
        Err(_) => Err(format!("cannot {what}: the path is not valid UTF-8")),
    })
}

fn read_file(a: &[KoliValue]) -> Value {
    on_path(&a[0], "read", |p| std::fs::read(p).map(Value::Str))
}

fn write_file(a: &[KoliValue]) -> Value {
    on_path(&a[0], "write", |p| {
        std::fs::write(p, bytes(&a[1])).map(|()| Value::Nothing)
    })
}

fn append_file(a: &[KoliValue]) -> Value {
    on_path(&a[0], "write", |p| {
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .create(true)
            .open(p)?;
        file.write_all(bytes(&a[1])).map(|()| Value::Nothing)
    })
}

fn exists(a: &[KoliValue]) -> Value {
    let found = std::str::from_utf8(bytes(&a[0])).is_ok_and(|p| std::path::Path::new(p).exists());
    Value::Word(BOOL, u64::from(found))
}

fn remove_file(a: &[KoliValue]) -> Value {
    on_path(&a[0], "remove", |p| {
        std::fs::remove_file(p).map(|()| Value::Nothing)
    })
}

fn make_dir(a: &[KoliValue]) -> Value {
    on_path(&a[0], "create", |p| {
        std::fs::create_dir_all(p).map(|()| Value::Nothing)
    })
}

fn list_dir(a: &[KoliValue]) -> Value {
    on_path(&a[0], "list", |p| {
        let mut names = std::fs::read_dir(p)?
            .map(|e| e.map(|e| e.file_name().to_string_lossy().into_owned().into_bytes()))
            .collect::<std::io::Result<Vec<_>>>()?;
        names.sort();
        Ok(Value::Strs(names))
    })
}

fn args(_: &[KoliValue]) -> Value {
    Value::Strs(
        runtime::args()
            .iter()
            .map(|a| a.clone().into_bytes())
            .collect(),
    )
}

fn env_var(a: &[KoliValue]) -> Value {
    let value = std::str::from_utf8(bytes(&a[0]))
        .ok()
        .and_then(std::env::var_os);
    value.map_or(Value::None, |v| {
        Value::Str(v.to_string_lossy().into_owned().into_bytes())
    })
}

fn exit(a: &[KoliValue]) -> Value {
    runtime::flush();
    std::process::exit(i32::try_from(a[0].a as i64).unwrap_or(1))
}

fn now_ms(_: &[KoliValue]) -> Value {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis());
    Value::Word(I64, i64::try_from(now).unwrap_or(i64::MAX) as u64)
}

fn ticks_ns(_: &[KoliValue]) -> Value {
    static START: OnceLock<Instant> = OnceLock::new();
    let ns = START.get_or_init(Instant::now).elapsed().as_nanos();
    Value::Word(I64, i64::try_from(ns).unwrap_or(i64::MAX) as u64)
}

fn sleep_ms(a: &[KoliValue]) -> Value {
    runtime::flush();
    let ms = u64::try_from(a[0].a as i64).unwrap_or(0);
    std::thread::sleep(std::time::Duration::from_millis(ms));
    Value::Nothing
}

/// Byte dello standard input già chiesti al sistema: da leggere sono `data[at..end]`.
struct Input {
    data: Vec<u8>,
    at: usize,
    end: usize,
}

thread_local! {
    // L'input lo legge solo il thread del programma: niente lucchetto a ogni riga.
    static INPUT: RefCell<Input> = const {
        RefCell::new(Input {
            data: Vec::new(),
            at: 0,
            end: 0,
        })
    };
}

/// Quanti byte si chiedono per volta.
const INPUT_SIZE: usize = 1 << 16;

/// Ciò che `next_line` ha già chiesto al sistema e non ha usato: sta prima del resto
/// dell'input.
pub fn leftover() -> Vec<u8> {
    INPUT.with_borrow_mut(|input| {
        let rest = input.data.get(input.at..input.end).unwrap_or(&[]).to_vec();
        input.at = input.end;
        rest
    })
}

/// La prossima riga senza il suo a capo; `None` alla fine o se non si può leggere. Ciò
/// che il programma ha stampato esce prima di aspettare altro input, e solo allora:
/// finché le righe sono già arrivate, leggerle non costa una scrittura ciascuna.
pub fn next_line(pos: i64) -> Option<Str> {
    INPUT.with_borrow_mut(|input| input.next_line(pos))
}

impl Input {
    fn next_line(&mut self, pos: i64) -> Option<Str> {
        // L'inizio di una riga che non sta tutta fra i byte già arrivati.
        let mut before = Vec::new();
        loop {
            if self.at == self.end && !self.fill(pos)? {
                break;
            }
            let ready = &self.data[self.at..self.end];
            let mut end = None;
            each_match(ready, b"\n", |i| {
                end = Some(i);
                false
            });
            let used = end.map_or(ready.len(), |i| i + 1);
            self.at += used;
            if let Some(end) = end.filter(|_| before.is_empty()) {
                let len = end - usize::from(ready[..end].last() == Some(&b'\r'));
                return Some(piece(ready, 0, len, pos));
            }
            if before.try_reserve(used).is_err() {
                koli_trap(T_LENGTH, pos);
            }
            before.extend_from_slice(&ready[..used]);
            if end.is_some() {
                break;
            }
        }
        if before.is_empty() {
            return None;
        }
        let line = match before.strip_suffix(b"\n") {
            Some(line) => line.strip_suffix(b"\r").unwrap_or(line),
            None => &before,
        };
        Some(from_parts(&[line], pos))
    }

    /// Chiede altri byte al sistema. Falso se sono finiti, `None` se non si può leggere.
    fn fill(&mut self, pos: i64) -> Option<bool> {
        runtime::flush();
        if self.data.is_empty() {
            if self.data.try_reserve_exact(INPUT_SIZE).is_err() {
                koli_trap(T_LENGTH, pos);
            }
            self.data.resize(INPUT_SIZE, 0);
        }
        loop {
            match std::io::stdin().lock().read(&mut self.data) {
                Ok(n) => {
                    (self.at, self.end) = (0, n);
                    return Some(n > 0);
                }
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(e) if e.kind() == std::io::ErrorKind::OutOfMemory => koli_trap(T_LENGTH, pos),
                Err(_) => return None,
            }
        }
    }
}

/// La chiama solo `foreign`, che per lei usa `next_line`: qui ne resta la firma.
fn read_line(_: &[KoliValue]) -> Value {
    Value::None
}

fn eprint(a: &[KoliValue]) -> Value {
    // Prima ciò che il programma ha già stampato, così l'ordine resta.
    runtime::flush();
    let mut line = bytes(&a[0]).to_vec();
    line.push(b'\n');
    let _ = std::io::stderr().write_all(&line);
    Value::Nothing
}

/// `f` di ogni byte di `s`.
fn each(s: &[u8], f: impl Fn(u8) -> u8) -> Value {
    let Some(mut out) = Building::new(s.len()) else {
        return Value::TooLarge;
    };
    out.put_each(s, f);
    Value::Text(out)
}

/// `from`, non vuoto, sostituito da `to` ovunque, da sinistra e senza sovrapposizioni.
fn replace(a: &[KoliValue]) -> Value {
    let (s, from, to) = (bytes(&a[0]), bytes(&a[1]), bytes(&a[2]));
    let Some(mut out) = Building::new(s.len()) else {
        return Value::TooLarge;
    };
    let mut done = 0;
    let mut fits = true;
    each_match(s, from, |i| {
        fits = out.reserve(i - done + to.len());
        if fits {
            out.put(&s[done..i]);
            out.put(to);
            done = i + from.len();
        }
        fits
    });
    if !fits || !out.reserve(s.len() - done) {
        return Value::TooLarge;
    }
    out.put(&s[done..]);
    Value::Text(out)
}

/// Quante volte `part`, non vuota, compare senza sovrapposizioni.
fn count(a: &[KoliValue]) -> Value {
    let mut n = 0;
    each_match(bytes(&a[0]), bytes(&a[1]), |_| {
        n += 1;
        true
    });
    Value::Word(I64, n)
}

fn upper(a: &[KoliValue]) -> Value {
    each(bytes(&a[0]), |b| b.to_ascii_uppercase())
}

fn lower(a: &[KoliValue]) -> Value {
    each(bytes(&a[0]), |b| b.to_ascii_lowercase())
}

const BASE64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
const BASE64_URL: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

/// Il valore di ogni byte nell'alfabeto, o -1.
const fn values(alphabet: &[u8; 64]) -> [i8; 256] {
    let mut out = [-1; 256];
    let mut i = 0;
    while i < 64 {
        out[alphabet[i] as usize] = i as i8;
        i += 1;
    }
    out
}

/// Solo l'alfabeto standard ha il riempimento.
fn base64_encode(a: &[KoliValue]) -> Value {
    let (s, url) = (bytes(&a[0]), a[1].a != 0);
    let table = if url { BASE64_URL } else { BASE64 };
    let Some(mut out) = Building::new(s.len().div_ceil(3) * 4) else {
        return Value::TooLarge;
    };
    let symbol = |v: u32| table[(v & 63) as usize];
    let done = hardware::base64_encode(s, url, &mut out);
    let (whole, rest) = s[done..].as_chunks::<3>();
    for &[x, y, z] in whole {
        let v = u32::from(x) << 16 | u32::from(y) << 8 | u32::from(z);
        out.put(&[symbol(v >> 18), symbol(v >> 12), symbol(v >> 6), symbol(v)]);
    }
    match *rest {
        [x] => {
            let v = u32::from(x) << 16;
            out.put(&[symbol(v >> 18), symbol(v >> 12)]);
            if !url {
                out.put(b"==");
            }
        }
        [x, y] => {
            let v = u32::from(x) << 16 | u32::from(y) << 8;
            out.put(&[symbol(v >> 18), symbol(v >> 12), symbol(v >> 6)]);
            if !url {
                out.put(b"=");
            }
        }
        _ => {}
    }
    Value::Text(out)
}

/// Rigido: lunghezza, riempimento, alfabeto e bit in più a zero.
fn base64_decode(a: &[KoliValue]) -> Value {
    const PLAIN: [i8; 256] = values(BASE64);
    const URL: [i8; 256] = values(BASE64_URL);
    let (s, url) = (bytes(&a[0]), a[1].a != 0);
    let table = if url { &URL } else { &PLAIN };
    let mut n = s.len();
    let fail = |what: &str, at: usize| Value::Fail(format!("{what} {at}").into_bytes());
    if url {
        if n % 4 == 1 {
            return fail("invalid length", n);
        }
    } else {
        if !n.is_multiple_of(4) {
            return fail("invalid length", n);
        }
        if n > 0 && s[n - 1] == b'=' {
            n -= 1;
            if s[n - 1] == b'=' {
                n -= 1;
            }
        }
    }
    let Some(mut out) = Building::new(n / 4 * 3 + 2) else {
        return Value::TooLarge;
    };
    let bad = |i: usize| {
        if s[i] == b'=' {
            fail("invalid padding at byte", i)
        } else {
            fail("invalid character at byte", i)
        }
    };
    let done = hardware::base64_decode(&s[..n], url, &mut out);
    let (whole, rest) = s[done..n].as_chunks::<4>();
    for (k, group) in whole.iter().enumerate() {
        let mut acc = 0u32;
        for (j, &c) in group.iter().enumerate() {
            let v = table[usize::from(c)];
            if v < 0 {
                return bad(done + 4 * k + j);
            }
            acc = acc << 6 | v as u32;
        }
        out.put(&[(acc >> 16) as u8, (acc >> 8) as u8, acc as u8]);
    }
    let mut acc = 0u32;
    for (j, &c) in rest.iter().enumerate() {
        let v = table[usize::from(c)];
        if v < 0 {
            return bad(done + 4 * whole.len() + j);
        }
        acc = acc << 6 | v as u32;
    }
    match rest.len() {
        2 => {
            if !acc.is_multiple_of(16) {
                return fail("non-zero trailing bits at byte", n - 1);
            }
            out.put(&[(acc >> 4) as u8]);
        }
        3 => {
            if !acc.is_multiple_of(4) {
                return fail("non-zero trailing bits at byte", n - 1);
            }
            out.put(&[(acc >> 10) as u8, (acc >> 2) as u8]);
        }
        _ => {}
    }
    Value::Text(out)
}

fn hex_encode(a: &[KoliValue]) -> Value {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let s = bytes(&a[0]);
    let Some(mut out) = Building::new(2 * s.len()) else {
        return Value::TooLarge;
    };
    let done = hardware::hex_encode(s, &mut out);
    for &c in &s[done..] {
        out.put(&[DIGITS[usize::from(c >> 4)], DIGITS[usize::from(c & 15)]]);
    }
    Value::Text(out)
}

fn hex_decode(a: &[KoliValue]) -> Value {
    let s = bytes(&a[0]);
    if !s.len().is_multiple_of(2) {
        return Value::Fail(format!("odd length {}", s.len()).into_bytes());
    }
    let nibble = |c: u8| match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        b'A'..=b'F' => Some(c - b'A' + 10),
        _ => None,
    };
    let Some(mut out) = Building::new(s.len() / 2) else {
        return Value::TooLarge;
    };
    let done = hardware::hex_decode(s, &mut out);
    for (k, &[high, low]) in s[done..].as_chunks::<2>().0.iter().enumerate() {
        match (nibble(high), nibble(low)) {
            (Some(high), Some(low)) => out.put(&[high << 4 | low]),
            (high, _) => {
                let at = done + 2 * k + usize::from(high.is_some());
                return Value::Fail(format!("invalid character at byte {at}").into_bytes());
            }
        }
    }
    Value::Text(out)
}

/// Mescola i blocchi nello stato di SHA-256 (FIPS 180-4).
fn compress(state: &mut [u32; 8], blocks: &[[u8; 64]]) {
    if hardware::sha256(state, blocks, &SHA256_KEYS) {
        return;
    }
    for block in blocks {
        compress_one(state, block);
    }
}

#[rustfmt::skip]
static SHA256_KEYS: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

fn compress_one(state: &mut [u32; 8], block: &[u8; 64]) {
    let mut w = [0u32; 64];
    for (word, bytes) in w.iter_mut().zip(block.as_chunks::<4>().0) {
        *word = u32::from_be_bytes(*bytes);
    }
    for t in 16..64 {
        let (x, y) = (w[t - 15], w[t - 2]);
        let s0 = x.rotate_right(7) ^ x.rotate_right(18) ^ (x >> 3);
        let s1 = y.rotate_right(17) ^ y.rotate_right(19) ^ (y >> 10);
        w[t] = w[t - 16]
            .wrapping_add(s0)
            .wrapping_add(w[t - 7])
            .wrapping_add(s1);
    }
    let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = *state;
    for (k, word) in SHA256_KEYS.iter().zip(w) {
        let big1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
        let big0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
        let choose = g ^ (e & (f ^ g));
        let major = (a & b) | (c & (a | b));
        let t1 = h
            .wrapping_add(big1)
            .wrapping_add(choose)
            .wrapping_add(*k)
            .wrapping_add(word);
        h = g;
        g = f;
        f = e;
        e = d.wrapping_add(t1);
        d = c;
        c = b;
        b = a;
        a = t1.wrapping_add(big0).wrapping_add(major);
    }
    for (s, v) in state.iter_mut().zip([a, b, c, d, e, f, g, h]) {
        *s = s.wrapping_add(v);
    }
}

/// I 32 byte dell'impronta.
fn sha256(a: &[KoliValue]) -> Value {
    let s = bytes(&a[0]);
    let mut state = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    let (whole, rest) = s.as_chunks::<64>();
    compress(&mut state, whole);
    // Gli ultimi byte, il segno 0x80, zeri e la lunghezza in bit: uno o due blocchi.
    let mut tail = [0u8; 128];
    tail[..rest.len()].copy_from_slice(rest);
    tail[rest.len()] = 0x80;
    let size = if rest.len() >= 56 { 128 } else { 64 };
    tail[size - 8..size].copy_from_slice(&(s.len() as u64).wrapping_mul(8).to_be_bytes());
    compress(&mut state, tail[..size].as_chunks::<64>().0);
    Value::Str(state.iter().flat_map(|v| v.to_be_bytes()).collect())
}

/// CRC-32 di IEEE; dove non lo fa il processore, otto byte per volta.
fn crc32(a: &[KoliValue]) -> Value {
    const TABLES: [[u32; 256]; 8] = {
        let mut t = [[0u32; 256]; 8];
        let mut i = 0;
        while i < 256 {
            let mut v = i as u32;
            let mut bit = 0;
            while bit < 8 {
                v = (v >> 1) ^ (0xedb8_8320 * (v & 1));
                bit += 1;
            }
            t[0][i] = v;
            i += 1;
        }
        let mut k = 1;
        while k < 8 {
            let mut i = 0;
            while i < 256 {
                t[k][i] = (t[k - 1][i] >> 8) ^ t[0][(t[k - 1][i] & 255) as usize];
                i += 1;
            }
            k += 1;
        }
        t
    };
    let at = |k: usize, v: u32| TABLES[k][(v & 255) as usize];
    let mut crc = !0u32;
    let s = bytes(&a[0]);
    let done = hardware::crc32(&mut crc, s);
    let (words, rest) = s[done..].as_chunks::<8>();
    for word in words {
        let word = u64::from_le_bytes(*word) ^ u64::from(crc);
        let (low, high) = (word as u32, (word >> 32) as u32);
        crc = at(7, low)
            ^ at(6, low >> 8)
            ^ at(5, low >> 16)
            ^ at(4, low >> 24)
            ^ at(3, high)
            ^ at(2, high >> 8)
            ^ at(1, high >> 16)
            ^ at(0, high >> 24);
    }
    for &c in rest {
        crc = (crc >> 8) ^ at(0, crc ^ u32::from(c));
    }
    Value::Word(I64, u64::from(!crc))
}

/// Un numero a caso per processo, per i semi delle tabelle hash: quelli di
/// `std::collections::HashMap`, dal sistema operativo.
/// Il codice generato non passa di qui, ma da `koli_hash`.
fn hash(a: &[KoliValue]) -> Value {
    let s = from_parts(&[bytes(&a[0])], 0);
    // SAFETY: `s` è viva fino alla riga dopo, e di nessun altro.
    let h = unsafe { koli_hash(s.word, s.tail, a[1].a as i64) };
    koli_release(s.word, s.tail);
    Value::Word(I64, h as u64)
}

fn seed(_: &[KoliValue]) -> Value {
    Value::Word(I64, RandomState::new().build_hasher().finish())
}
