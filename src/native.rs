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
//! fn sin(x: f64) -> f64                // cos tan asin acos atan exp ln log10
//! fn atan2(y: f64, x: f64) -> f64      // log2 floor ceil round trunc; e pow
//! ```

use std::io::{BufRead, Write};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::sync::OnceLock;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use crate::foreign::{KoliValue, Value, BOOL, I64};
use crate::runtime;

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

/// Nome, firma come in una dichiarazione (vedi `check::ffi_code`) e funzione.
const FUNCTIONS: [(&str, &str, Native); 15] = [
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

/// La prossima riga con il suo a capo, o ciò che resta; vuota alla fine. Ciò che il
/// programma ha stampato esce prima di aspettare altro input, e solo allora: finché le
/// righe sono già arrivate, leggerle non costa una scrittura ciascuna.
fn line_of_input() -> std::io::Result<Vec<u8>> {
    /// I byte che il lettore di `stdin` ha ancora, senza chiederne al sistema.
    static BUFFERED: AtomicUsize = AtomicUsize::new(0);
    let mut input = std::io::stdin().lock();
    let mut line = Vec::new();
    loop {
        if BUFFERED.load(Relaxed) == 0 {
            runtime::flush();
        }
        let ready = match input.fill_buf() {
            Ok(ready) => ready,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        let end = ready.iter().position(|&b| b == b'\n');
        let used = end.map_or(ready.len(), |i| i + 1);
        line.extend_from_slice(&ready[..used]);
        BUFFERED.store(ready.len() - used, Relaxed);
        input.consume(used);
        if end.is_some() || used == 0 {
            return Ok(line);
        }
    }
}

fn read_line(_: &[KoliValue]) -> Value {
    match line_of_input() {
        Ok(mut line) if !line.is_empty() => {
            if line.last() == Some(&b'\n') {
                line.pop();
                if line.last() == Some(&b'\r') {
                    line.pop();
                }
            }
            Value::Str(line)
        }
        _ => Value::None,
    }
}

fn eprint(a: &[KoliValue]) -> Value {
    // Prima ciò che il programma ha già stampato, così l'ordine resta.
    runtime::flush();
    let mut line = bytes(&a[0]).to_vec();
    line.push(b'\n');
    let _ = std::io::stderr().write_all(&line);
    Value::Nothing
}
