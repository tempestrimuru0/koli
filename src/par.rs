//! Esecuzione dei `par for`: un pool di thread creato al primo uso.
//!
//! I blocchi di giri si assegnano in ordine crescente, sotto il mutex, insieme alla
//! registrazione del blocco attivo di ogni thread. Chi va in trap registra il
//! proprio blocco, ferma le assegnazioni e si parcheggia per sempre. Il principale
//! aspetta solo i blocchi più bassi di quello in trap, poi stampa ed esce: un
//! blocco più alto può anche non terminare mai. Ogni blocco più basso di uno
//! assegnato è già assegnato, quindi il risultato non dipende dal numero di thread.

use std::cell::Cell;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::Relaxed, Ordering::SeqCst};
use std::sync::{Condvar, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use crate::runtime::{die, koli_trap, T_SPLIT};

pub const MAX_THREADS: usize = 256;

/// Corpo compilato di un `par for`: esegue i giri `lo..hi`.
type Body = extern "C" fn(i64, i64, *const u8);

#[derive(Clone, Copy)]
struct Job {
    body: Body,
    /// Indirizzo dei valori catturati, nello stack di chi aspetta la fine.
    env: usize,
    count: u64,
    chunk: u64,
    blocks: u64,
}

#[derive(Default)]
struct State {
    job: Option<Job>,
    epoch: u64,
    /// Thread che non hanno ancora lasciato il lavoro corrente; un thread
    /// parcheggiato per un trap non conta più.
    busy: usize,
    /// Primo blocco non ancora assegnato.
    next: u64,
    /// Blocco in esecuzione su ogni thread del pool.
    active: Vec<Option<u64>>,
    /// (blocco, codice, posizione) del trap nel blocco più basso.
    trap: Option<(u64, i64, i64)>,
}

static STATE: Mutex<State> = Mutex::new(State {
    job: None,
    epoch: 0,
    busy: 0,
    next: 0,
    active: Vec::new(),
    trap: None,
});
static START: Condvar = Condvar::new();
static DONE: Condvar = Condvar::new();
/// Quanti thread ha chiesto chi lancia il programma; 0, uno per processore.
static THREADS: AtomicUsize = AtomicUsize::new(1);
/// `State::epoch` e `State::busy` per chi aspetta senza prendere il mutex.
static EPOCH: AtomicU64 = AtomicU64::new(0);
static BUSY: AtomicUsize = AtomicUsize::new(0);
/// Falso con più thread che processori: aspettare senza dormire li toglierebbe a
/// chi lavora.
static SPIN: AtomicBool = AtomicBool::new(false);
/// Per quanto si aspetta svegli, prima di dormire: svegliare un thread costa più di
/// molti `par for` piccoli.
const AWAKE: Duration = Duration::from_micros(50);
/// Quanti blocchi per thread: molti, perché chi va più piano ne faccia meno; pochi se il
/// `par for` precedente è durato meno di `SHORT`, perché prenderne uno costa.
const MANY: u64 = 8;
const FEW: u64 = 3;
const SHORT: Duration = Duration::from_micros(200);
static BRIEF: AtomicBool = AtomicBool::new(false);
static STACK: AtomicUsize = AtomicUsize::new(0);
static POOL: OnceLock<usize> = OnceLock::new();

thread_local! {
    /// (thread del pool, blocco in esecuzione): `Some` solo dentro un blocco.
    static BLOCK: Cell<Option<(usize, u64)>> = const { Cell::new(None) };
}

pub fn configure(threads: Option<usize>, stack: usize) {
    THREADS.store(threads.unwrap_or(0), SeqCst);
    STACK.store(stack, SeqCst);
}

/// I processori si contano al primo `par for`: su Linux costa la lettura di alcuni
/// file, che un programma senza thread non deve pagare all'avvio.
fn processors() -> usize {
    static COUNT: OnceLock<usize> = OnceLock::new();
    *COUNT.get_or_init(|| std::thread::available_parallelism().map_or(1, |n| n.get()))
}

fn threads() -> usize {
    match THREADS.load(SeqCst) {
        0 => processors().min(MAX_THREADS),
        n => n,
    }
}

/// Un'attesa sveglia che dura così tanto più di `AWAKE` ha perso il processore.
const LOST: Duration = Duration::from_millis(1);
/// Attese perse di fila prima di smettere di aspettare svegli.
const MISSES: u32 = 3;

/// Aspetta sveglio che `ready` sia vero, al più per `AWAKE`; poi chi chiama dorme.
/// Cede il processore a ogni giro, se qualcun altro lo vuole: con il processore occupato
/// da altri può riaverlo molto dopo, e allora si riprova sempre più di rado.
fn stay_awake(ready: impl Fn() -> bool) {
    thread_local! {
        /// Le attese perse di fila, e quante ancora saltarne.
        static PENALTY: Cell<(u32, u32)> = const { Cell::new((0, 0)) };
    }
    if !SPIN.load(SeqCst) || ready() {
        return;
    }
    let (misses, skip) = PENALTY.get();
    if skip > 0 {
        PENALTY.set((misses, skip - 1));
        return;
    }
    let start = Instant::now();
    while !ready() && start.elapsed() < AWAKE {
        for _ in 0..32 {
            std::hint::spin_loop();
        }
        std::thread::yield_now();
    }
    // Conta il tempo, non `ready`: chi ha ceduto il processore può trovarlo vero tardi.
    PENALTY.set(if start.elapsed() < LOST {
        (0, 0)
    } else {
        let misses = misses + 1;
        let skip = if misses < MISSES {
            0
        } else {
            16 << (misses - MISSES).min(6)
        };
        (misses, skip)
    });
}

fn lock() -> MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Numero di thread effettivamente avviati, con lo stesso stack del principale.
fn pool() -> usize {
    *POOL.get_or_init(|| {
        let threads = threads();
        SPIN.store(threads <= processors(), SeqCst);
        (0..threads)
            .take_while(|&index| {
                std::thread::Builder::new()
                    .stack_size(STACK.load(SeqCst))
                    .spawn(move || worker(index))
                    .is_ok()
            })
            .count()
    })
}

fn worker(index: usize) {
    let mut seen = 0;
    loop {
        stay_awake(|| EPOCH.load(SeqCst) != seen);
        let job = {
            let mut s = lock();
            while s.epoch == seen {
                s = START.wait(s).unwrap_or_else(PoisonError::into_inner);
            }
            seen = s.epoch;
            s.job
        };
        if let Some(job) = job {
            let mut next = take(index, job.blocks);
            while let Some(block) = next {
                // Un blocco assegnato si esegue sempre, anche se intanto c'è un trap.
                BLOCK.set(Some((index, block)));
                let lo = block * job.chunk;
                let hi = job.count.min(lo + job.chunk);
                (job.body)(lo as i64, hi as i64, job.env as *const u8);
                BLOCK.set(None);
                next = take(index, job.blocks);
            }
        }
        leave(&mut lock());
    }
}

/// Il thread ha finito il blocco che aveva, se ne aveva uno: gli assegna il successivo e
/// lo registra come attivo.
fn take(index: usize, blocks: u64) -> Option<u64> {
    let mut s = lock();
    s.active[index] = None;
    if s.trap.is_some() {
        // Il principale può aspettare proprio il blocco finito.
        DONE.notify_all();
        return None;
    }
    if s.next >= blocks {
        return None;
    }
    let block = s.next;
    s.next += 1;
    s.active[index] = Some(block);
    Some(block)
}

/// Vero finché il principale deve aspettare: senza trap tutti i thread, perché
/// `env` sta nel suo stack; con un trap solo i blocchi più bassi.
fn must_wait(s: &State) -> bool {
    match s.trap {
        None => s.busy > 0,
        Some((trapped, ..)) => s.active.iter().flatten().any(|&b| b < trapped),
    }
}

fn leave(s: &mut State) {
    s.busy -= 1;
    BUSY.store(s.busy, SeqCst);
    if s.busy == 0 {
        DONE.notify_all();
    }
}

/// Se il thread sta eseguendo un blocco, registra il trap e non ritorna.
pub fn trap_in_block(code: i64, pos: i64) {
    trap_with_text(code, pos, None);
}

/// Come `trap_in_block`; il testo di un `panic` si tiene se il trap è quello
/// che si stamperà.
pub fn trap_with_text(code: i64, pos: i64, text: Option<&[u8]>) {
    let Some((index, block)) = BLOCK.get() else {
        return;
    };
    {
        let mut s = lock();
        if s.trap.is_none_or(|t| block < t.0) {
            s.trap = Some((block, code, pos));
            if let Some(text) = text {
                crate::runtime::set_panic_text(text);
            }
        }
        s.active[index] = None;
        s.busy -= 1;
        BUSY.store(s.busy, SeqCst);
        DONE.notify_all();
    }
    loop {
        std::thread::park();
    }
}

/// Controlla la divisione di un array di `len` elementi e ritorna il numero di giri.
pub extern "C" fn koli_split(start: i64, end: i64, by: i64, len: i64, pos: i64) -> i64 {
    let count = end.checked_sub(start).map(|d| d.max(0));
    match count {
        Some(n) if by >= 1 && n.checked_mul(by) == Some(len) => n,
        _ => koli_trap(T_SPLIT, pos),
    }
}

/// Esegue `body` sui giri `0..count` e aspetta la fine.
pub extern "C" fn koli_par(body: Body, count: i64, env: *const u8) {
    if count <= 0 {
        return;
    }
    // Con un solo thread, o già dentro un `par for`, si esegue qui in sequenza.
    let workers = if BLOCK.get().is_some() || threads() == 1 {
        0
    } else {
        pool()
    };
    if workers == 0 {
        body(0, count, env);
        return;
    }
    let count = count as u64;
    let each = if BRIEF.load(Relaxed) { FEW } else { MANY };
    let chunk = count.div_ceil(workers as u64 * each).max(1);
    let start = Instant::now();
    let trap = {
        let mut s = lock();
        s.next = 0;
        s.active.clear();
        s.active.resize(workers, None);
        s.job = Some(Job {
            body,
            env: env as usize,
            count,
            chunk,
            blocks: count.div_ceil(chunk),
        });
        s.busy = workers;
        s.epoch += 1;
        BUSY.store(workers, SeqCst);
        EPOCH.store(s.epoch, SeqCst);
        START.notify_all();
        drop(s);
        stay_awake(|| BUSY.load(SeqCst) == 0);
        let mut s = lock();
        while must_wait(&s) {
            s = DONE.wait(s).unwrap_or_else(PoisonError::into_inner);
        }
        s.trap
    };
    BRIEF.store(start.elapsed() < SHORT, Relaxed);
    // Qui altri blocchi possono essere ancora in esecuzione: `die` non ritorna,
    // quindi `env` resta valido fino all'uscita del processo.
    if let Some((_, code, pos)) = trap {
        die(code, pos);
    }
}
