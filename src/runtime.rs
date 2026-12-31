//! Funzioni chiamate dal codice generato. Nessuna di queste può andare in panic.

use std::alloc::Layout;
use std::cell::UnsafeCell;
use std::collections::VecDeque;
use std::io::{IsTerminal, Write};
use std::sync::atomic::Ordering::Relaxed;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Condvar, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Duration;

use crate::diag::LineMap;
use crate::float;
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
/// Varianti di T03 con un messaggio loro: il codice stampato è il byte basso.
pub const T_SLICE: i64 = T_INDEX | 1 << 8;
pub const T_EMPTY: i64 = T_INDEX | 2 << 8;
pub const T_BYTE: i64 = T_INDEX | 3 << 8;
pub const T_SEPARATOR: i64 = T_INDEX | 4 << 8;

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

/// Come `alloc_counted`, ma senza contarlo e nullo se la memoria è finita.
pub fn try_alloc(size: usize) -> *mut u8 {
    match Layout::from_size_align(size.max(1), HEADER) {
        // SAFETY: il layout non è vuoto.
        Ok(layout) => unsafe { pages::alloc(layout, false) },
        Err(_) => std::ptr::null_mut(),
    }
}

/// Rende un blocco di `try_alloc`.
///
/// # Safety
/// `p` viene da `try_alloc` con lo stesso `size`, e nessuno lo usa più.
pub unsafe fn unalloc(p: *mut u8, size: usize) {
    if let Ok(layout) = Layout::from_size_align(size.max(1), HEADER) {
        pages::dealloc(p, layout);
    }
}

/// Da ora un blocco di `try_alloc` è come uno di `alloc_counted`.
pub fn adopt() {
    count_alloc();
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
        T_SLICE => "slice out of range",
        T_EMPTY => "`pop` on an empty array",
        T_BYTE => "`chr` needs a number from 0 to 255",
        T_SEPARATOR => "`split` needs a separator that is not empty",
        T_LENGTH => "invalid length or out of memory",
        T_CONVERSION => "invalid conversion",
        T_SHIFT => "shift out of range",
        T_PANIC | T_EXTERN => "",
        _ => "invalid split into parts for `par for`",
    };
    flush();
    let (file, (line, col)) = match SOURCE.get() {
        Some((f, m)) => (m.file(pos as u32).unwrap_or(f), m.line_col(pos as u32)),
        None => ("?", (0, 0)),
    };
    let shown = code & 0xff;
    let mut text = format!("trap[T{shown:02}] {file}:{line}:{col}: {msg}").into_bytes();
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
    flush();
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

// Standard output. Verso un terminale ogni riga esce subito. Verso un file o una pipe le
// righe si raccolgono in `PENDING`, con una sola scrittura per blocco invece di una per
// riga, ed escono: a blocco pieno, prima di ogni attesa e di ogni uscita del programma,
// prima di ciò che va su stderr o di una libreria esterna, e al più tardi dopo
// `PATIENCE`. I byte e il loro ordine sono quelli di prima.

const OUT_SIZE: usize = 1 << 16;
const PATIENCE: Duration = Duration::from_millis(10);

/// Righe intere: `data[..sent]` sono già uscite, `data[sent..len]` no.
///
/// Le accoda un thread solo, quello del programma (`print` non può stare in un `par
/// for`): scrive oltre `len`, che poi allunga, senza lucchetto. Farle uscire e
/// ricominciare da capo chiede `OUTPUT`, e ricomincia solo il thread del programma: chi
/// svuota legge così byte che nessuno tocca più.
struct Pending {
    data: UnsafeCell<[u8; OUT_SIZE]>,
    len: AtomicUsize,
    sent: AtomicUsize,
    /// Il thread che sta scrivendo sullo standard output, o 0.
    writer: AtomicUsize,
}

// SAFETY: `data` la scrive un thread solo, oltre `len`; gli altri leggono prima di `len`.
unsafe impl Sync for Pending {}

static PENDING: Pending = Pending {
    data: UnsafeCell::new([0; OUT_SIZE]),
    len: AtomicUsize::new(0),
    sent: AtomicUsize::new(0),
    writer: AtomicUsize::new(0),
};

/// Un numero diverso per ogni thread vivo, mai 0.
fn this_thread() -> usize {
    thread_local!(static MARK: u8 = const { 0 });
    MARK.with(|mark| std::ptr::from_ref(mark) as usize)
}

/// Prende il posto di chi scrive. Lo contende solo chi salva le righe di un processo
/// che muore, e quello non lo lascia più. Può essere già di questo thread, se lo stack è
/// finito mentre scriveva.
fn claim() {
    let me = this_thread();
    loop {
        match (PENDING.writer).compare_exchange(0, me, Ordering::AcqRel, Ordering::Acquire) {
            Ok(_) => return,
            Err(other) if other == me => return,
            Err(_) => std::thread::sleep(Duration::from_millis(1)),
        }
    }
}

fn unclaim() {
    PENDING.writer.store(0, Ordering::Release);
}

#[derive(Clone, Copy)]
enum Mode {
    /// Nessuno ha ancora stampato.
    Unknown,
    Terminal,
    /// File o pipe, senza chi svuoti dopo un po': ogni riga subito.
    Direct,
    Held,
}

static OUTPUT: Mutex<Mode> = Mutex::new(Mode::Unknown);
/// In `PENDING` ci sono righe da far uscire.
static FILLED: Condvar = Condvar::new();
/// Vero se il modo è `Held`: le righe si accodano senza lucchetto.
static HELD: AtomicBool = AtomicBool::new(false);
/// Vero se chi svuota aspetta `FILLED`.
static IDLE: AtomicBool = AtomicBool::new(false);

fn output() -> MutexGuard<'static, Mode> {
    OUTPUT.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Scrive ciò che resta. Solo con il lucchetto `OUTPUT`.
fn send() {
    let mut out = std::io::stdout().lock();
    claim();
    let len = PENDING.len.load(Ordering::Acquire);
    // SAFETY: i primi `len` byte sono scritti, e finché c'è il lucchetto restano così.
    let data = unsafe { std::slice::from_raw_parts(PENDING.data.get().cast::<u8>(), len) };
    let mut sent = PENDING.sent.load(Relaxed);
    while sent < len {
        match out.write(&data[sent..]) {
            Ok(n) if n > 0 => sent += n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            // Chi legge non c'è più.
            _ => break,
        }
        PENDING.sent.store(sent, Ordering::Release);
    }
    let _ = out.flush();
    // Ciò che non si è potuto scrivere non si riprova.
    PENDING.sent.store(len, Ordering::Release);
    unclaim();
}

/// Come `send`, e si ricomincia dall'inizio di `PENDING`. Solo con il lucchetto, e solo
/// dal thread che stampa.
fn drain() {
    send();
    claim();
    PENDING.len.store(0, Ordering::Release);
    PENDING.sent.store(0, Ordering::Release);
    unclaim();
}

/// Tutto ciò che il programma ha stampato esce ora.
pub fn flush() {
    let _held = output();
    send();
}

/// Il thread che fa uscire le righe rimaste in `PENDING` per `PATIENCE`.
fn sweep() {
    let waiting = || PENDING.len.load(Ordering::Acquire) != PENDING.sent.load(Relaxed);
    let mut held = output();
    loop {
        if !waiting() {
            IDLE.store(true, Ordering::SeqCst);
            // Chi ha stampato nello stesso istante può non aver visto `IDLE`, e la sua riga
            // non essere ancora arrivata qui: si riguarda una volta dopo un po'. Chi stampa
            // più tardi lo vede e chiama.
            held = (FILLED.wait_timeout(held, PATIENCE)).map_or_else(|e| e.into_inner().0, |w| w.0);
            while !waiting() {
                held = FILLED.wait(held).unwrap_or_else(PoisonError::into_inner);
            }
            IDLE.store(false, Relaxed);
        }
        drop(held);
        std::thread::sleep(PATIENCE);
        held = output();
        send();
    }
}

/// Una riga scritta subito, senza passare da `PENDING`.
fn now(line: &[u8]) {
    let mut out = std::io::stdout().lock();
    claim();
    let _ = out.write_all(line);
    let _ = out.write_all(b"\n");
    let _ = out.flush();
    unclaim();
}

/// Il modo di questo processo, e per `Held` chi svuota e chi salva.
fn start() -> Mode {
    if std::io::stdout().is_terminal() {
        return Mode::Terminal;
    }
    let flusher = std::thread::Builder::new().stack_size(1 << 16).spawn(sweep);
    if flusher.is_err() {
        return Mode::Direct;
    }
    HELD.store(true, Relaxed);
    Mode::Held
}

/// Una riga che si scrive direttamente in `PENDING`.
pub struct Line {
    at: usize,
}

impl Line {
    /// `None` se le righe non si raccolgono. Solo dal thread del programma.
    #[inline]
    pub fn start() -> Option<Line> {
        HELD.load(Relaxed).then(|| Line {
            at: PENDING.len.load(Relaxed),
        })
    }

    /// Accoda `text`; falso se non ci sta, con il posto per l'a capo.
    #[inline]
    pub fn put(&mut self, text: &[u8]) -> bool {
        if text.len() >= OUT_SIZE - self.at {
            return false;
        }
        // SAFETY: `at + text.len() < OUT_SIZE`; oltre `len` scrive solo questo thread, e
        // `text` non sta in `PENDING`.
        unsafe { copy_short(text, PENDING.data.get().cast::<u8>().add(self.at)) };
        self.at += text.len();
        true
    }

    /// Come `put`, dei primi `len` byte di `text`, al più 16.
    #[inline]
    fn put_short(&mut self, text: u128, len: usize) -> bool {
        if 16 >= OUT_SIZE - self.at {
            return false;
        }
        // SAFETY: come in `put`; ciò che va oltre `len` lo copre il resto della riga.
        unsafe {
            let to = PENDING.data.get().cast::<u8>().add(self.at);
            to.cast::<[u8; 16]>().write(text.to_le_bytes());
        }
        self.at += len;
        true
    }

    /// Le cifre vanno subito al loro posto: scritte altrove, copiarle vuol dire aspettarle.
    #[inline]
    pub fn put_i64(&mut self, v: i64) -> bool {
        if 20 >= OUT_SIZE - self.at {
            return false;
        }
        let digits = v.unsigned_abs();
        let sign = usize::from(v < 0);
        let len = float::count(digits);
        // SAFETY: segno e cifre sono al più 20 byte, e come in `put` stanno in `PENDING`,
        // dove oltre `len` scrive solo questo thread.
        let room = unsafe {
            let to = PENDING.data.get().cast::<u8>().add(self.at);
            to.write(b'-');
            std::slice::from_raw_parts_mut(to.add(sign), len)
        };
        float::digits(digits, room, len);
        self.at += sign + len;
        true
    }

    #[inline]
    pub fn put_f64(&mut self, v: f64) -> bool {
        match float::shortest(v, &mut [0; float::ROOM]) {
            float::Text::Short(text, len) => self.put_short(text, len),
            float::Text::Long(text) => self.put(text),
        }
    }

    /// L'a capo: da ora la riga può uscire.
    #[inline]
    pub fn end(self) {
        // SAFETY: `put` lascia sempre un posto, e `len` è minore di `OUT_SIZE` da `start`.
        unsafe { PENDING.data.get().cast::<u8>().add(self.at).write(b'\n') };
        PENDING.len.store(self.at + 1, Ordering::Release);
        // Si guarda `IDLE` dopo aver scritto `len`: vedi `sweep`.
        std::sync::atomic::compiler_fence(Ordering::SeqCst);
        if IDLE.load(Relaxed) {
            wake();
        }
    }
}

#[cold]
fn wake() {
    // `IDLE` lo toglie `sweep`: se prima passa un `flush`, torna ad aspettare senza uscire
    // dal ciclo, e la riga dopo deve chiamarlo ancora.
    let _held = output();
    FILLED.notify_one();
}

/// Copia `text`, quasi sempre corto, senza chiamare `memcpy`.
///
/// # Safety
/// `to` ha posto per `text`, che non si sovrappone.
#[inline]
unsafe fn copy_short(text: &[u8], to: *mut u8) {
    let (n, from) = (text.len(), text.as_ptr());
    // Due pezzi della stessa misura, uno all'inizio e uno alla fine.
    if n > 16 {
        std::ptr::copy_nonoverlapping(from, to, n);
    } else if n >= 8 {
        let (a, b) = (
            from.cast::<u64>().read_unaligned(),
            from.add(n - 8).cast::<u64>().read_unaligned(),
        );
        to.cast::<u64>().write_unaligned(a);
        to.add(n - 8).cast::<u64>().write_unaligned(b);
    } else if n >= 4 {
        let (a, b) = (
            from.cast::<u32>().read_unaligned(),
            from.add(n - 4).cast::<u32>().read_unaligned(),
        );
        to.cast::<u32>().write_unaligned(a);
        to.add(n - 4).cast::<u32>().write_unaligned(b);
    } else {
        for i in 0..n {
            to.add(i).write(*from.add(i));
        }
    }
}

/// Una riga di `print`, senza l'a capo.
pub fn print_line(text: &[u8]) {
    if let Some(mut line) = Line::start() {
        if line.put(text) {
            return line.end();
        }
    }
    print_apart(text);
}

/// Come `print_line`, se non si può accodare subito.
#[cold]
fn print_apart(line: &[u8]) {
    let mut mode = output();
    if let Mode::Unknown = *mode {
        *mode = start();
    }
    match *mode {
        Mode::Held => {}
        // Un terminale Windows rifiuta i byte non UTF-8: solo lì si sostituiscono,
        // per non perdere la riga.
        Mode::Terminal => return now(String::from_utf8_lossy(line).as_bytes()),
        _ => return now(line),
    }
    if line.len() >= OUT_SIZE - PENDING.len.load(Relaxed) {
        drain();
        if line.len() >= OUT_SIZE {
            return now(line);
        }
    }
    drop(mode);
    let mut held = Line {
        at: PENDING.len.load(Relaxed),
    };
    held.put(line);
    held.end();
}

/// Quando il processo muore senza passare da `flush` (lo stack esaurito), le righe
/// rimaste si scrivono con la sola chiamata di sistema.
pub mod crash {
    use super::{claim, Ordering, PENDING};

    /// Le righe che non sono ancora uscite. Se un altro thread sta scrivendo si aspetta
    /// che finisca: chiudere il processo gli taglierebbe la scrittura. Se scriveva
    /// questo, manca ciò che viene dopo l'ultima scrittura riuscita.
    fn rest() -> (*const u8, usize) {
        claim();
        let sent = PENDING.sent.load(Ordering::Acquire);
        let len = PENDING.len.load(Ordering::Acquire);
        // SAFETY: `sent` e `len` sono nei limiti di `data`.
        let at = unsafe { PENDING.data.get().cast::<u8>().add(sent) };
        (at, len.saturating_sub(sent))
    }

    #[cfg(unix)]
    pub fn watch() {
        use std::ffi::c_void;
        extern "C" {
            fn signal(number: i32, handler: extern "C" fn(i32)) -> usize;
            fn write(file: i32, data: *const c_void, len: usize) -> isize;
        }
        const SIGABRT: i32 = 6;
        extern "C" fn save(_: i32) {
            let (mut at, mut len) = rest();
            while len > 0 {
                // SAFETY: `at` ha `len` byte scritti.
                let n = unsafe { write(1, at.cast(), len) };
                if n <= 0 {
                    break;
                }
                // SAFETY: `write` non ne scrive più di `len`.
                at = unsafe { at.add(n as usize) };
                len -= n as usize;
            }
        }
        // Lo stack esaurito finisce in `abort`; al ritorno il processo muore come prima.
        // SAFETY: il gestore usa solo un'atomica e `write`.
        unsafe { signal(SIGABRT, save) };
    }

    /// Un gestore vettoriale, l'ultimo, dopo quello di Rust che scrive il messaggio. Il
    /// processo finisce qui, con il codice che avrebbe avuto: il codice generato non ha
    /// le tabelle per risalire i suoi riquadri, e il sistema, che cerca lungo tutto lo
    /// stack chi gestisca l'errore, può girare a vuoto per minuti.
    #[cfg(windows)]
    pub fn watch() {
        use std::ffi::c_void;
        extern "system" {
            fn AddVectoredExceptionHandler(
                first: u32,
                handler: extern "system" fn(*const *const u32) -> i32,
            ) -> *mut c_void;
            fn GetCurrentProcess() -> *mut c_void;
            fn GetStdHandle(which: u32) -> *mut c_void;
            fn TerminateProcess(process: *mut c_void, code: u32) -> i32;
            fn WriteFile(
                file: *mut c_void,
                data: *const u8,
                len: u32,
                written: *mut u32,
                overlapped: *mut c_void,
            ) -> i32;
        }
        const STD_OUTPUT_HANDLE: u32 = -11i32 as u32;
        const STACK_OVERFLOW: u32 = 0xC000_00FD;
        extern "system" fn save(what: *const *const u32) -> i32 {
            // SAFETY: il sistema passa `EXCEPTION_POINTERS`, il cui primo campo punta
            // al record che comincia con il codice.
            if unsafe { **what } == STACK_OVERFLOW {
                let (at, len) = rest();
                let mut written = 0;
                if len > 0 {
                    // SAFETY: `at` ha `len` byte scritti.
                    unsafe {
                        let out = GetStdHandle(STD_OUTPUT_HANDLE);
                        WriteFile(out, at, len as u32, &mut written, std::ptr::null_mut());
                    }
                }
                // SAFETY: il processo è questo.
                unsafe { TerminateProcess(GetCurrentProcess(), STACK_OVERFLOW) };
            }
            // Le altre eccezioni proseguono.
            0
        }
        // SAFETY: il gestore usa solo un'atomica e chiamate di sistema.
        unsafe { AddVectoredExceptionHandler(0, save) };
    }

    #[cfg(not(any(unix, windows)))]
    pub fn watch() {}
}

/// Come `decimal`, ma in un numero solo, dal byte più basso, e quanti byte sono: per
/// farne una stringa corta. `None` se sono più di 16; oltre il testo ci sono zeri.
#[inline]
pub fn short_decimal(v: i64) -> Option<(u128, usize)> {
    let size = v.unsigned_abs();
    if size >= 1_000_000_000_000_000 {
        return None;
    }
    // Di zero resta l'ultima cifra.
    let (text, len) = if size < 100_000_000 {
        let all = float::eight(size);
        let skip = (all | 1 << 56).trailing_zeros() / 8;
        let text = (all | float::ZEROS as u64) >> (8 * skip);
        (u128::from(text), 8 - skip as usize)
    } else {
        let all = float::sixteen(size);
        let skip = all.trailing_zeros() / 8;
        ((all | float::ZEROS) >> (8 * skip), 16 - skip as usize)
    };
    Some(if v < 0 {
        (text << 8 | u128::from(b'-'), len + 1)
    } else {
        (text, len)
    })
}

/// Le cifre di `v` nel fondo di `buffer`.
pub fn decimal(v: i64, buffer: &mut [u8; 20]) -> &[u8] {
    let mut at = float::digits(v.unsigned_abs(), buffer, 20);
    if v < 0 {
        at -= 1;
        buffer[at] = b'-';
    }
    &buffer[at..]
}

pub extern "C" fn koli_print_i64(v: i64) {
    if let Some(mut line) = Line::start() {
        if line.put_i64(v) {
            return line.end();
        }
    }
    print_line(decimal(v, &mut [0; 20]));
}

/// La forma più corta che si rilegge uguale, sempre con `.` o esponente (o `inf`, `NaN`).
pub extern "C" fn koli_print_f64(v: f64) {
    if let Some(mut line) = Line::start() {
        if line.put_f64(v) {
            return line.end();
        }
    }
    let mut buffer = [0; float::ROOM];
    print_apart(float::shortest(v, &mut buffer).bytes(&mut [0; 16]));
}

pub extern "C" fn koli_print_bool(v: i64) {
    print_line(if v != 0 { b"true" } else { b"false" });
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
