//! Le funzioni `extern`: caricare la libreria dinamica, passare gli argomenti e
//! leggere la risposta. Il formato è quello che la crate `koli-ffi` conosce.
//! Nessuna di queste funzioni può andare in panic.

use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock, PoisonError};

use crate::native;
use crate::runtime::{self, T_EXTERN, T_LENGTH};
use crate::strings::{bytes, from_parts, Building, Str};

/// Un valore che attraversa l'ABI: un'etichetta e due parole.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct KoliValue {
    pub tag: i64,
    pub a: u64,
    pub b: u64,
}

// Le etichette. 1..=7 sono anche i codici dei tipi nella firma di una funzione.
const NOTHING: i64 = 0;
pub const I64: i64 = 1;
const F64: i64 = 2;
pub const BOOL: i64 = 3;
const STR: i64 = 4;
const I64S: i64 = 5;
const F64S: i64 = 6;
const STRS: i64 = 7;
const NONE: i64 = 8;
const FAIL: i64 = 9;
const PANIC: i64 = 10;

type Give = unsafe extern "C" fn(*mut c_void, *const KoliValue);
type Function = unsafe extern "C" fn(*const KoliValue, usize, *mut c_void, Give);

/// La risposta, già copiata nella memoria di koli.
pub enum Value {
    Nothing,
    /// `i64`, `f64` (i suoi bit) o `bool`.
    Word(i64, u64),
    Str(Vec<u8>),
    /// Una `str` già nel blocco dove resterà.
    Text(Building),
    /// `[i64]` o `[f64]`.
    Words(i64, Vec<u64>),
    Strs(Vec<Vec<u8>>),
    None,
    Fail(Vec<u8>),
    Panic(Vec<u8>),
    /// Non c'è memoria per la risposta.
    TooLarge,
}

#[derive(Default)]
struct Reply {
    value: Option<Result<Value, &'static str>>,
    twice: bool,
}

/// `len` elementi a partire da `ptr`, controllati: con `len` zero il puntatore
/// non si guarda.
///
/// # Safety
/// Se non è nullo, `ptr` ha `len` elementi: lo promette la libreria.
unsafe fn slice<'a, T>(ptr: u64, len: u64) -> Result<&'a [T], &'static str> {
    if len == 0 {
        return Ok(&[]);
    }
    let size = std::mem::size_of::<T>() as u64;
    let fits = len
        .checked_mul(size)
        .is_some_and(|n| n <= isize::MAX as u64);
    let aligned = ptr.is_multiple_of(std::mem::align_of::<T>() as u64);
    if ptr == 0 || !fits || !aligned {
        return Err("returned an invalid pointer or length");
    }
    Ok(std::slice::from_raw_parts(
        ptr as usize as *const T,
        len as usize,
    ))
}

/// # Safety
/// `v` è il valore che la libreria sta dando, con la sua memoria ancora viva.
unsafe fn copy(v: KoliValue) -> Result<Value, &'static str> {
    let text = |ptr, len| slice::<u8>(ptr, len).map(<[u8]>::to_vec);
    Ok(match v.tag {
        NOTHING => Value::Nothing,
        I64 | F64 => Value::Word(v.tag, v.a),
        BOOL => Value::Word(BOOL, u64::from(v.a != 0)),
        STR => Value::Str(text(v.a, v.b)?),
        I64S | F64S => Value::Words(v.tag, slice::<u64>(v.a, v.b)?.to_vec()),
        STRS => Value::Strs(
            slice::<[u64; 2]>(v.a, v.b)?
                .iter()
                .map(|&[ptr, len]| text(ptr, len))
                .collect::<Result<_, _>>()?,
        ),
        NONE => Value::None,
        FAIL => Value::Fail(text(v.a, v.b)?),
        PANIC => Value::Panic(text(v.a, v.b)?),
        _ => return Err("returned a value of an unknown type"),
    })
}

/// Registra soltanto: un trap qui uscirebbe con dei frame della libreria aperti.
///
/// # Safety
/// `ctx` è il `Reply` di `call`, `value` è leggibile.
unsafe extern "C" fn give(ctx: *mut c_void, value: *const KoliValue) {
    let reply = &mut *ctx.cast::<Reply>();
    if reply.value.is_some() {
        reply.twice = true;
    } else if value.is_null() {
        reply.value = Some(Err("returned a null value"));
    } else {
        reply.value = Some(copy(*value));
    }
}

/// Una funzione già trovata, con la sua firma.
struct Resolved {
    /// `modulo.nome` non serve: bastano libreria e nome, per i messaggi.
    name: String,
    /// I codici dei parametri.
    params: Vec<i64>,
    /// `?`, `!` o niente, e il codice del valore, `NOTHING` se non c'è.
    wrap: Option<u8>,
    ret: i64,
    function: Code,
}

#[derive(Clone, Copy)]
enum Code {
    /// Di una libreria dinamica.
    Library(Function),
    /// Del runtime, `extern "koli"`.
    Koli(native::Native),
    /// `read_line`, che scrive la risposta già al suo posto.
    Line,
}

/// Il file di ogni libreria, per `koli run`.
static PATHS: OnceLock<Vec<(String, PathBuf)>> = OnceLock::new();

pub fn set_libraries(paths: Vec<(String, PathBuf)>) {
    let _ = PATHS.set(paths);
}

/// Il nome del file di una libreria dinamica su questo sistema.
pub fn file_name(library: &str) -> String {
    if cfg!(windows) {
        format!("{library}.dll")
    } else {
        format!("lib{library}.so")
    }
}

/// Dove sta la libreria: quella registrata da `koli run`, o accanto al programma.
fn path_of(library: &str) -> Result<PathBuf, String> {
    if let Some(found) = PATHS.get().and_then(|p| p.iter().find(|l| l.0 == library)) {
        return Ok(found.1.clone());
    }
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let dir = exe.parent().unwrap_or(Path::new("."));
    Ok(dir.join(file_name(library)))
}

#[cfg(windows)]
mod system {
    use std::ffi::{c_char, c_void};
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;

    extern "system" {
        fn LoadLibraryExW(name: *const u16, file: *mut c_void, flags: u32) -> *mut c_void;
        fn GetProcAddress(module: *mut c_void, name: *const c_char) -> *mut c_void;
    }

    /// Le sue dipendenze si cercano nella sua cartella e in System32, mai nel PATH.
    const FLAGS: u32 = 0x100 | 0x800;

    pub fn open(path: &Path) -> Result<*mut c_void, String> {
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        // SAFETY: il percorso è assoluto e terminato da zero.
        let module = unsafe { LoadLibraryExW(wide.as_ptr(), std::ptr::null_mut(), FLAGS) };
        if module.is_null() {
            return Err(std::io::Error::last_os_error().to_string());
        }
        Ok(module)
    }

    /// `name` è terminato da zero.
    pub fn symbol(module: *mut c_void, name: &[u8]) -> *const c_void {
        // SAFETY: `module` viene da `open`, `name` finisce con zero.
        unsafe { GetProcAddress(module, name.as_ptr().cast()) }
    }
}

#[cfg(not(windows))]
mod system {
    use std::ffi::{c_char, c_int, c_void, CStr};
    use std::os::unix::ffi::OsStrExt;
    use std::path::Path;

    #[link(name = "dl")]
    extern "C" {
        fn dlopen(name: *const u8, flags: c_int) -> *mut c_void;
        fn dlsym(module: *mut c_void, name: *const u8) -> *const c_void;
        fn dlerror() -> *const c_char;
    }

    const RTLD_NOW: c_int = 2;

    pub fn open(path: &Path) -> Result<*mut c_void, String> {
        let mut name = path.as_os_str().as_bytes().to_vec();
        name.push(0);
        // SAFETY: il percorso è terminato da zero.
        let module = unsafe { dlopen(name.as_ptr(), RTLD_NOW) };
        if module.is_null() {
            // SAFETY: dopo un fallimento `dlerror` rende una stringa.
            let why = unsafe { dlerror() };
            return Err(if why.is_null() {
                "cannot open".into()
            } else {
                // SAFETY: come sopra.
                unsafe { CStr::from_ptr(why) }
                    .to_string_lossy()
                    .into_owned()
            });
        }
        Ok(module)
    }

    pub fn symbol(module: *mut c_void, name: &[u8]) -> *const c_void {
        // SAFETY: `module` viene da `open`, `name` finisce con zero.
        unsafe { dlsym(module, name.as_ptr()) }
    }
}

/// Legge `libreria\0nome\0firma` e trova la funzione. Le librerie non si
/// scaricano mai.
fn resolve(decl: &[u8]) -> Result<Resolved, String> {
    let bad = || "invalid declaration".to_string();
    let mut parts = std::str::from_utf8(decl).map_err(|_| bad())?.split('\0');
    let (Some(library), Some(name), Some(signature)) = (parts.next(), parts.next(), parts.next())
    else {
        return Err(bad());
    };
    let (params, ret) = signature.split_once('>').ok_or_else(bad)?;
    let code_of = |c: u8| i64::from(c.wrapping_sub(b'0'));
    let wrap = ret.bytes().next().filter(|&c| c == b'?' || c == b'!');
    let ret = ret.as_bytes().get(usize::from(wrap.is_some())).copied();

    let code = if (library, name) == ("koli", "read_line") {
        Code::Line
    } else if library == "koli" {
        Code::Koli(native::function(name).ok_or_else(bad)?)
    } else {
        Code::Library(load(library, name)?)
    };
    Ok(Resolved {
        name: format!("{library}.{name}"),
        params: params.bytes().map(code_of).collect(),
        wrap,
        ret: ret.map_or(NOTHING, code_of),
        function: code,
    })
}

/// La funzione `koli1_name` di una libreria dinamica, che si carica.
fn load(library: &str, name: &str) -> Result<Function, String> {
    let path = path_of(library)?;
    let module = std::path::absolute(&path)
        .map_err(|e| e.to_string())
        .and_then(|p| system::open(&p))
        .map_err(|e| {
            format!(
                "cannot load library `{library}` from {}: {e}",
                path.display()
            )
        })?;
    let symbol = system::symbol(module, format!("koli1_{name}\0").as_bytes());
    if symbol.is_null() {
        return Err(format!(
            "library `{library}` has no function `{name}` (symbol `koli1_{name}`)"
        ));
    }
    // SAFETY: il nome `koli1_` dice che la funzione segue l'ABI di koli.
    Ok(unsafe { std::mem::transmute::<*const c_void, Function>(symbol) })
}

/// Le funzioni trovate, per numero: la prima chiamata le risolve.
fn resolved(k: usize, decl: &[u8]) -> Result<&'static Resolved, String> {
    static TABLE: Mutex<Vec<Option<&'static Resolved>>> = Mutex::new(Vec::new());
    // Le prime, che sono quasi sempre tutte, si rileggono senza lucchetto.
    static FIRST: [OnceLock<&'static Resolved>; 64] = [const { OnceLock::new() }; 64];
    let first = FIRST.get(k);
    if let Some(&found) = first.and_then(OnceLock::get) {
        return Ok(found);
    }
    let mut table = TABLE.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(&Some(found)) = table.get(k) {
        if let Some(first) = first {
            let _ = first.set(found);
        }
        return Ok(found);
    }
    let found: &'static Resolved = Box::leak(Box::new(resolve(decl)?));
    if table.len() <= k {
        table.resize(k + 1, None);
    }
    table[k] = Some(found);
    Ok(found)
}

/// Il nome di un tipo, per dire cosa non torna.
fn type_name(tag: i64) -> &'static str {
    const NAMES: [&str; 11] = [
        "nothing", "i64", "f64", "bool", "str", "[i64]", "[f64]", "[str]", "none", "an error",
        "a panic",
    ];
    usize::try_from(tag)
        .ok()
        .and_then(|t| NAMES.get(t))
        .map_or("?", |n| n)
}

fn stop(text: String, pos: i64) -> ! {
    runtime::flush();
    runtime::set_panic_text(text.as_bytes());
    runtime::die(T_EXTERN, pos)
}

/// Chiama la funzione con gli argomenti di `args`, i valori piatti dei parametri.
///
/// # Safety
/// `args` li ha come dice la firma, e le stringhe e gli array sono vivi.
unsafe fn call(f: &Resolved, args: *const i64) -> Reply {
    // Le coppie (puntatore, lunghezza) di ogni `[str]`: vivono fino al ritorno.
    let mut lists: Vec<Vec<[u64; 2]>> = Vec::new();
    // Con pochi parametri, come quasi sempre, non si alloca niente.
    let mut few = [KoliValue { tag: 0, a: 0, b: 0 }; 8];
    let mut many = Vec::new();
    let values: &mut [KoliValue] = if f.params.len() <= few.len() {
        &mut few[..f.params.len()]
    } else {
        many.resize(f.params.len(), few[0]);
        &mut many
    };
    let mut at = args;
    // I byte di una stringa corta stanno nelle parole: il puntatore deve venire
    // dal posto in cui sono, mai da una copia.
    let pair = |s: &Str| {
        let text = bytes(s);
        [text.as_ptr() as u64, text.len() as u64]
    };
    for (&tag, value) in f.params.iter().zip(values.iter_mut()) {
        let (a, b, width) = match tag {
            STR => {
                let [a, b] = pair(&*at.cast::<Str>());
                (a, b, 2)
            }
            I64S | F64S => (at.read() as u64, at.add(1).read() as u64, 2),
            STRS => {
                let data = at.read() as *const Str;
                let len = at.add(1).read() as usize;
                let list: Vec<[u64; 2]> = (0..len).map(|i| pair(&*data.add(i))).collect();
                let out = (list.as_ptr() as u64, len as u64, 2);
                lists.push(list);
                out
            }
            _ => (at.read() as u64, 0, 1),
        };
        *value = KoliValue { tag, a, b };
        at = at.add(width);
    }
    let mut reply = Reply::default();
    match f.function {
        Code::Library(function) => {
            // La libreria può scrivere sullo stesso standard output, o non tornare.
            runtime::flush();
            function(
                values.as_ptr(),
                values.len(),
                std::ptr::addr_of_mut!(reply).cast(),
                give,
            )
        }
        Code::Koli(function) => reply.value = Some(Ok(function(values))),
        // `koli_extern` risponde da sé.
        Code::Line => {}
    }
    reply
}

/// Scrive un valore nei suoi posti; il blocco di un array c'è anche se è vuoto.
///
/// # Safety
/// `out` ha i posti del tipo del valore.
unsafe fn store(value: Value, out: *mut i64, pos: i64) {
    match value {
        Value::Word(_, w) => out.write(w as i64),
        Value::Str(text) => out.cast::<Str>().write(from_parts(&[&text], pos)),
        Value::Text(text) => out.cast::<Str>().write(text.done(pos)),
        Value::Words(_, words) => {
            let len = words.len() as i64;
            let data = runtime::koli_new(len, 8, pos);
            std::ptr::copy_nonoverlapping(words.as_ptr(), data.cast::<u64>(), words.len());
            out.write(data as i64);
            out.add(1).write(len);
        }
        Value::Strs(texts) => {
            let len = texts.len() as i64;
            let data = runtime::koli_new(len, std::mem::size_of::<Str>() as i64, pos);
            for (i, text) in texts.iter().enumerate() {
                data.cast::<Str>().add(i).write(from_parts(&[text], pos));
            }
            out.write(data as i64);
            out.add(1).write(len);
        }
        Value::Nothing | Value::None | Value::Fail(_) | Value::Panic(_) | Value::TooLarge => {}
    }
}

/// Controlla la risposta contro il tipo dichiarato e la scrive in `out`, già a
/// zero: di `T?` e `T!` l'etichetta è il primo posto, 1 se il valore c'è.
///
/// # Safety
/// `out` ha i posti del tipo dichiarato.
unsafe fn write(f: &Resolved, value: Value, out: *mut i64, pos: i64) {
    let width = match f.ret {
        NOTHING => 0,
        STR.. => 2,
        _ => 1,
    };
    let places = match f.wrap {
        None => width,
        Some(b'?') => 1 + width,
        // Etichetta, messaggio e, se non è una `str` che ne prende il posto, valore.
        Some(_) if f.ret == STR => 3,
        Some(_) => 3 + width,
    };
    out.write_bytes(0, places);
    let tag = match &value {
        Value::Nothing => NOTHING,
        Value::Word(tag, _) | Value::Words(tag, _) => *tag,
        Value::Str(_) | Value::Text(_) => STR,
        Value::Strs(_) => STRS,
        Value::None => NONE,
        Value::Fail(_) => FAIL,
        Value::Panic(_) => PANIC,
        Value::TooLarge => runtime::koli_trap(T_LENGTH, pos),
    };
    match (value, f.wrap) {
        (Value::Panic(text), _) => {
            let text = String::from_utf8_lossy(&text);
            stop(format!("`{}`: {text}", f.name), pos)
        }
        (Value::None, Some(b'?')) => {}
        (Value::Fail(text), Some(b'!')) => {
            out.add(1).cast::<Str>().write(from_parts(&[&text], pos));
        }
        (value, wrap) if tag == f.ret => {
            let at = match wrap {
                None => 0,
                Some(b'?') => 1,
                Some(_) if f.ret == STR => 1,
                Some(_) => 3,
            };
            if wrap.is_some() {
                out.write(1);
            }
            store(value, out.add(at), pos);
        }
        _ => stop(
            format!(
                "`{}` returned {}, the declaration says {}",
                f.name,
                type_name(tag),
                type_name(f.ret)
            ),
            pos,
        ),
    }
}

/// Una chiamata a una funzione `extern`, la numero `k`.
///
/// # Safety
/// Le parole di `decl` sono di una stringa viva; `args` e `out` hanno i posti dei
/// parametri e del ritorno che la dichiarazione dice.
pub unsafe extern "C" fn koli_extern(
    k: i64,
    decl_word: i64,
    decl_tail: i64,
    args: *const i64,
    out: *mut i64,
    pos: i64,
) {
    let decl = Str {
        word: decl_word,
        tail: decl_tail,
    };
    let f = match resolved(k as usize, bytes(&decl)) {
        Ok(f) => f,
        Err(e) => stop(e, pos),
    };
    if let Code::Line = f.function {
        // Di `str?`: l'etichetta e il valore.
        let line = native::next_line(pos);
        out.write(i64::from(line.is_some()));
        let line = line.unwrap_or(Str { word: 0, tail: 0 });
        out.add(1).cast::<Str>().write(line);
        return;
    }
    let reply = call(f, args);
    if reply.twice {
        stop(format!("`{}` returned more than once", f.name), pos);
    }
    match reply.value {
        Some(Ok(value)) => write(f, value, out, pos),
        Some(Err(why)) => stop(format!("`{}` {why}", f.name), pos),
        None => stop(format!("`{}` returned without a value", f.name), pos),
    }
}
