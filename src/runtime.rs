//! Funzioni chiamate dal codice generato. Nessuna di queste può andare in panic.

use std::alloc::Layout;
use std::collections::VecDeque;
use std::io::Write;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock, PoisonError};

use crate::diag::LineMap;
use crate::pages;

pub const T_OVERFLOW: i64 = 1;
pub const T_DIV_ZERO: i64 = 2;
pub const T_INDEX: i64 = 3;
pub const T_LENGTH: i64 = 4;
pub const T_CONVERSION: i64 = 5;
pub const T_SPLIT: i64 = 6;
pub const T_SHIFT: i64 = 7;
pub const T_PANIC: i64 = 8;
/// Una funzione `extern` che non si trova o non risponde come dichiarato.
pub const T_EXTERN: i64 = 9;

/// Il testo del `panic` che si sta per stampare.
static PANIC_TEXT: std::sync::Mutex<Vec<u8>> = std::sync::Mutex::new(Vec::new());

pub fn set_panic_text(text: &[u8]) {
    *PANIC_TEXT.lock().unwrap_or_else(|e| e.into_inner()) = text.to_vec();
}

static SOURCE: OnceLock<(String, LineMap)> = OnceLock::new();
static ALLOCS: AtomicU64 = AtomicU64::new(0);
static LIVE: AtomicU64 = AtomicU64::new(0);
/// Vero con `--stats`: solo allora si contano i blocchi. Altrimenti, e sempre in un
/// eseguibile, i thread di un `par for` che allocano non si contendono i contatori.
static COUNTING: AtomicBool = AtomicBool::new(false);

/// Da chiamare prima del programma, se poi si chiedono le `stats`.
pub fn set_counting() {
    COUNTING.store(true, Relaxed);
}

#[inline]
fn count_alloc() {
    if COUNTING.load(Relaxed) {
        ALLOCS.fetch_add(1, Relaxed);
        LIVE.fetch_add(1, Relaxed);
    }
}

#[inline]
fn count_free() {
    if COUNTING.load(Relaxed) {
        LIVE.fetch_sub(1, Relaxed);
    }
}
/// Ingressi nei cicli vettoriali, contati solo con `--stats`.
static SIMD: AtomicU64 = AtomicU64::new(0);

pub extern "C" fn koli_count_simd() {
    SIMD.fetch_add(1, Relaxed);
}

pub fn simd_entries() -> u64 {
    SIMD.load(Relaxed)
}
static CHECK_MEMORY: AtomicBool = AtomicBool::new(false);

/// Modalità di verifica: blocchi liberati sporcati e intestazioni controllate.
pub fn set_check_memory() {
    CHECK_MEMORY.store(true, Relaxed);
}

/// File e sorgente del programma in esecuzione, per la posizione dei trap;
/// `listing` è quello di `LineMap::listed`.
pub fn set_source(listing: &str, src: &str) {
    let file = listing.split('\0').next().unwrap_or_default();
    let _ = SOURCE.set((file.to_string(), LineMap::listed(src, listing)));
}

/// Gli argomenti del programma, dopo `--`.
static ARGS: OnceLock<Vec<String>> = OnceLock::new();

pub fn set_args(args: Vec<String>) {
    let _ = ARGS.set(args);
}

pub fn args() -> &'static [String] {
    ARGS.get().map_or(&[], Vec::as_slice)
}

pub fn checking() -> bool {
    CHECK_MEMORY.load(Relaxed)
}

/// In modalità di verifica i blocchi liberati, sporcati, restano qui per un po':
/// una doppia liberazione o un uso dopo la liberazione leggono così memoria ancora
/// nostra e sporca. La coda ha un limite in byte.
static QUARANTINE: Mutex<(VecDeque<(usize, Layout)>, usize)> = Mutex::new((VecDeque::new(), 0));
const QUARANTINE_BYTES: usize = 16 << 20;

/// # Safety
/// `p` viene da `alloc` con `layout` e non è già stato liberato.
#[inline]
unsafe fn discard(p: *mut u8, layout: Layout) {
    if !checking() {
        pages::dealloc(p, layout);
        return;
    }
    quarantine(p, layout);
}

/// # Safety
/// Come `discard`.
#[inline(never)]
unsafe fn quarantine(p: *mut u8, layout: Layout) {
    p.write_bytes(POISON, layout.size());
    let mut q = QUARANTINE.lock().unwrap_or_else(PoisonError::into_inner);
    q.0.push_back((p as usize, layout));
    q.1 += layout.size();
    while q.1 > QUARANTINE_BYTES {
        let Some((old, l)) = q.0.pop_front() else {
            break;
        };
        q.1 -= l.size();
        pages::dealloc(old as *mut u8, l);
    }
}

/// Blocco di `size` byte allineato a 16, contato da `--stats`.
pub fn alloc_counted(size: usize, pos: i64) -> *mut u8 {
    let Ok(layout) = Layout::from_size_align(size.max(1), HEADER) else {
        koli_trap(T_LENGTH, pos)
    };
    // SAFETY: il layout non è vuoto.
    let p = unsafe { pages::alloc(layout, false) };
    if p.is_null() {
        koli_trap(T_LENGTH, pos);
    }
    count_alloc();
    p
}

/// # Safety
/// `p` viene da `alloc_counted` con lo stesso `size` e non è già stato liberato.
pub unsafe fn free_counted(p: *mut u8, size: usize) {
    count_free();
    match Layout::from_size_align(size.max(1), HEADER) {
        Ok(layout) => discard(p, layout),
        Err(_) => corrupted(),
    }
}

/// (blocchi allocati, blocchi non ancora liberati)
pub fn stats() -> (u64, u64) {
    (ALLOCS.load(Relaxed), LIVE.load(Relaxed))
}

pub extern "C" fn koli_trap(code: i64, pos: i64) -> ! {
    // Dentro un blocco di `par for` il trap si registra e basta: lo stampa il principale.
    crate::par::trap_in_block(code, pos);
    die(code, pos)
}

/// Stampa il trap ed esce con 101.
pub fn die(code: i64, pos: i64) -> ! {
    let msg = match code {
        T_OVERFLOW => "integer overflow",
        T_DIV_ZERO => "division by zero",
        T_INDEX => "index out of bounds",
        T_LENGTH => "invalid length or out of memory",
        T_CONVERSION => "invalid conversion",
        T_SHIFT => "shift out of range",
        T_PANIC | T_EXTERN => "",
        _ => "invalid split into parts for `par for`",
    };
    let _ = std::io::stdout().flush();
    let (file, (line, col)) = match SOURCE.get() {
        Some((f, m)) => (m.file(pos as u32).unwrap_or(f), m.line_col(pos as u32)),
        None => ("?", (0, 0)),
    };
    let mut text = format!("trap[T{code:02}] {file}:{line}:{col}: {msg}").into_bytes();
    if code == T_PANIC || code == T_EXTERN {
        text.extend_from_slice(&PANIC_TEXT.lock().unwrap_or_else(|e| e.into_inner()));
    }
    text.push(b'\n');
    let _ = std::io::stderr().write_all(&text);
    std::process::exit(101);
}

/// Ogni array ha davanti ai dati `{controllo, capacità}`; `ptr` punta ai dati.
#[repr(C)]
struct Header {
    check: u64,
    capacity: i64,
}

const HEADER: usize = std::mem::size_of::<Header>();
const MAGIC: u64 = 0x6b6f_6c69_a11c_a7ed;

/// Il blocco di tutti gli array di capacità 0: un `[]` non chiede memoria. Nessuno
/// ci scrive, e crescendo se ne lascia il posto a un blocco vero.
#[repr(C, align(16))]
struct Empty(Header);
static EMPTY: Empty = Empty(Header {
    check: MAGIC,
    capacity: 0,
});
/// Byte con cui si sporcano i blocchi liberati in modalità di verifica.
const POISON: u8 = 0xdd;

fn layout(capacity: i64, size: i64) -> Option<Layout> {
    let bytes = usize::try_from(capacity)
        .ok()?
        .checked_mul(usize::try_from(size).ok()?)?
        .checked_add(HEADER)?;
    Layout::from_size_align(bytes, HEADER).ok()
}

/// Nuovo blocco per `capacity` elementi; ritorna il puntatore ai dati.
/// Con `zeroed` i dati sono a zero, altrimenti vanno scritti dal chiamante.
fn block(capacity: i64, size: i64, zeroed: bool, pos: i64) -> *mut u8 {
    let Some(l) = layout(capacity, size) else {
        koli_trap(T_LENGTH, pos)
    };
    // In modalità di verifica ogni array ha il suo blocco, così una doppia
    // liberazione si vede.
    if capacity == 0 && !checking() {
        return std::ptr::from_ref(&EMPTY)
            .cast::<u8>()
            .cast_mut()
            .wrapping_add(HEADER);
    }
    // SAFETY: il layout comprende sempre l'intestazione, quindi non è vuoto.
    unsafe {
        let p = pages::alloc(l, zeroed);
        if p.is_null() {
            koli_trap(T_LENGTH, pos);
        }
        p.cast::<Header>().write(Header {
            check: MAGIC ^ capacity as u64,
            capacity,
        });
        p.add(HEADER)
    }
}

pub fn corrupted() -> ! {
    let _ = std::io::stdout().flush();
    let _ = writeln!(
        std::io::stderr(),
        "koli: internal error: invalid memory of an array or a string"
    );
    std::process::exit(1);
}

/// Vero se l'intestazione davanti a `data` è integra: un blocco liberato è sporco.
///
/// # Safety
/// `data` viene da `block` ed è vivo o in quarantena.
unsafe fn intact(data: *const u8) -> bool {
    let header = data.sub(HEADER).cast::<Header>().read();
    header.check == MAGIC ^ header.capacity as u64
}

/// Libera il blocco. La dimensione viene dalla capacità, mai dalla lunghezza.
///
/// # Safety
/// `data` deve venire da `block` con lo stesso `size`, e non essere già liberato.
unsafe fn release(data: *mut u8, size: i64) {
    if checking() && !intact(data) {
        corrupted();
    }
    let p = data.sub(HEADER);
    let header = p.cast::<Header>().read();
    if header.capacity == 0 && !checking() {
        return;
    }
    let Some(l) = layout(header.capacity, size) else {
        corrupted()
    };
    discard(p, l);
}

/// Scrive in `len` elementi da `size` byte la copia di quello che sta in `value`.
///
/// # Safety
/// `value` ha `size` byte, `data` ne ha `len * size`; `size` è 1 o multiplo di 8.
pub unsafe fn fill(data: *mut u8, len: i64, size: i64, value: *const u8) {
    let (len, size) = (len as usize, size as usize);
    if size == 1 {
        data.write_bytes(*value, len);
    } else if size == 8 {
        let v = value.cast::<u64>().read();
        std::slice::from_raw_parts_mut(data.cast::<u64>(), len).fill(v);
    } else if size == 16 {
        let v = value.cast::<[u64; 2]>().read();
        std::slice::from_raw_parts_mut(data.cast::<[u64; 2]>(), len).fill(v);
    } else {
        for i in 0..len {
            std::ptr::copy_nonoverlapping(value, data.add(i * size), size);
        }
    }
}

/// Un blocco di array, contato da `--stats`.
pub fn new_block(len: i64, size: i64, zeroed: bool, pos: i64) -> *mut u8 {
    let data = block(len, size, zeroed, pos);
    count_alloc();
    data
}

/// In modalità di verifica si controlla che l'intestazione sia integra.
///
/// # Safety
/// `data` viene da `block` ed è vivo o in quarantena.
pub unsafe fn verify(data: *const u8) {
    if checking() && !intact(data) {
        corrupted();
    }
}

/// Libera un blocco di array, senza guardare gli elementi.
///
/// # Safety
/// `data` viene da `new_block` o `koli_push` con lo stesso `size`.
pub unsafe fn free_block(data: *mut u8, size: i64) {
    count_free();
    release(data, size);
}

/// `len` elementi di `size` byte che il chiamante scrive subito, tutti.
pub extern "C" fn koli_new(len: i64, size: i64, pos: i64) -> *mut u8 {
    let data = block(len, size, false, pos);
    count_alloc();
    data
}

/// Un blocco di capacità doppia con gli stessi `len` elementi, al posto di `data`.
///
/// # Safety
/// Come `koli_push`.
#[cold]
unsafe fn larger(data: *mut u8, len: i64, size: i64, pos: i64) -> *mut u8 {
    let p = data.sub(HEADER);
    let old = p.cast::<Header>().read().capacity;
    let capacity = old.saturating_mul(2).max(4);
    if old == 0 && !checking() {
        return block(capacity, size, false, pos);
    }
    if checking() {
        // Il vecchio blocco va in quarantena, quindi serve una copia.
        let new = block(capacity, size, false, pos);
        std::ptr::copy_nonoverlapping(data, new, (len * size) as usize);
        release(data, size);
        return new;
    }
    let Some(to) = layout(capacity, size) else {
        koli_trap(T_LENGTH, pos)
    };
    let Some(from) = layout(old, size) else {
        corrupted()
    };
    let new = pages::grow(p, from, to);
    if new.is_null() {
        koli_trap(T_LENGTH, pos);
    }
    new.cast::<Header>().write(Header {
        check: MAGIC ^ capacity as u64,
        capacity,
    });
    new.add(HEADER)
}

/// Accoda l'elemento in `value` e ritorna il puntatore, nuovo se l'array è cresciuto.
///
/// # Safety
/// `data` è un array proprietario di `len` elementi da `size` byte; `value` ne ha uno.
pub unsafe extern "C" fn koli_push(
    data: *mut u8,
    len: i64,
    size: i64,
    value: *const u8,
    pos: i64,
) -> *mut u8 {
    let capacity = (*data.sub(HEADER).cast::<Header>()).capacity;
    let data = if len < capacity {
        data
    } else {
        if COUNTING.load(Relaxed) {
            ALLOCS.fetch_add(1, Relaxed);
        }
        larger(data, len, size, pos)
    };
    std::ptr::copy_nonoverlapping(value, data.add((len * size) as usize), size as usize);
    data
}

/// Quanti `true` fra gli `n` byte di un `[bool]`.
///
/// # Safety
/// `p` ha `n` byte, ciascuno 0 o 1.
pub unsafe extern "C" fn koli_count_true(p: *const u8, n: i64) -> i64 {
    let bytes = std::slice::from_raw_parts(p, n as usize);
    // A gruppi di 255 la somma sta in un byte, che il compilatore vettorizza meglio.
    bytes
        .chunks(255)
        .map(|c| i64::from(c.iter().fold(0u8, |sum, &b| sum.wrapping_add(b))))
        .sum()
}

pub extern "C" fn koli_print_i64(v: i64) {
    let _ = writeln!(std::io::stdout(), "{v}");
}

/// La forma più corta che si rilegge uguale, sempre con `.` o esponente (o `inf`, `NaN`).
pub extern "C" fn koli_print_f64(v: f64) {
    let _ = writeln!(std::io::stdout(), "{v:?}");
}

pub extern "C" fn koli_print_bool(v: i64) {
    let _ = writeln!(std::io::stdout(), "{}", v != 0);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_arrays_share_a_block_until_they_grow() {
        let (a, b) = (koli_new(0, 8, 0), koli_new(0, 1, 0));
        // SAFETY: ogni array si libera una volta; quello condiviso non si scrive.
        unsafe {
            // Con la modalità di verifica di un altro test ogni array ha il suo.
            assert!(checking() || a == b);
            assert!(a.align_offset(HEADER) == 0 && intact(a));
            let value = 7i64;
            let grown = koli_push(a, 0, 8, std::ptr::from_ref(&value).cast(), 0);
            assert!(grown != b && grown.cast::<i64>().read() == 7);
            free_block(grown, 8);
            free_block(b, 1);
        }
    }

    #[test]
    fn freed_array_headers_are_caught() {
        set_check_memory();
        let data = block(4, 8, true, 0);
        // SAFETY: il blocco liberato resta in quarantena, quindi leggibile.
        unsafe {
            assert!(intact(data));
            release(data, 8);
            assert!(!intact(data), "doppia liberazione");
            assert!(!intact(data.add(16)), "puntatore in mezzo a un array");
        }
    }
}
