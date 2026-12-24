//! Esecuzione dei `par for`: un pool di thread creato al primo uso.
//!
//! I blocchi di giri si assegnano in ordine crescente, sotto il mutex, insieme alla
//! registrazione del blocco attivo di ogni thread. Chi va in trap registra il
//! proprio blocco, ferma le assegnazioni e si parcheggia per sempre. Il principale
//! aspetta solo i blocchi più bassi di quello in trap, poi stampa ed esce: un
//! blocco più alto può anche non terminare mai. Ogni blocco più basso di uno
//! assegnato è già assegnato, quindi il risultato non dipende dal numero di thread.

use std::cell::Cell;
use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
use std::sync::{Condvar, Mutex, MutexGuard, OnceLock, PoisonError};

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
static THREADS: AtomicUsize = AtomicUsize::new(1);
static STACK: AtomicUsize = AtomicUsize::new(0);
static POOL: OnceLock<usize> = OnceLock::new();

thread_local! {
    /// (thread del pool, blocco in esecuzione): `Some` solo dentro un blocco.
    static BLOCK: Cell<Option<(usize, u64)>> = const { Cell::new(None) };
}

pub fn configure(threads: Option<usize>, stack: usize) {
    let threads = threads.unwrap_or_else(|| {
        std::thread::available_parallelism().map_or(1, |n| n.get().min(MAX_THREADS))
    });
    THREADS.store(threads, SeqCst);
    STACK.store(stack, SeqCst);
}

fn lock() -> MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Numero di thread effettivamente avviati, con lo stesso stack del principale.
fn pool() -> usize {
    *POOL.get_or_init(|| {
        (0..THREADS.load(SeqCst))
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
        let job = {
            let mut s = lock();
            while s.epoch == seen {
                s = START.wait(s).unwrap_or_else(PoisonError::into_inner);
            }
            seen = s.epoch;
            s.job
        };
        if let Some(job) = job {
            while let Some(block) = take(index, job.blocks) {
                // Un blocco assegnato si esegue sempre, anche se intanto c'è un trap.
                BLOCK.set(Some((index, block)));
                let lo = block * job.chunk;
                let hi = job.count.min(lo + job.chunk);
                (job.body)(lo as i64, hi as i64, job.env as *const u8);
                BLOCK.set(None);
                let mut s = lock();
                s.active[index] = None;
                // Il principale può aspettare proprio questo blocco.
                if s.trap.is_some() {
                    DONE.notify_all();
                }
            }
        }
        leave(&mut lock());
    }
}

/// Assegna al thread il blocco successivo e lo registra come attivo.
fn take(index: usize, blocks: u64) -> Option<u64> {
    let mut s = lock();
    if s.trap.is_some() || s.next >= blocks {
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
    let workers = if THREADS.load(SeqCst) == 1 || BLOCK.get().is_some() {
        0
    } else {
        pool()
    };
    if workers == 0 {
        body(0, count, env);
        return;
    }
    let count = count as u64;
    let chunk = count.div_ceil(workers as u64 * 8).max(1);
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
        START.notify_all();
        while must_wait(&s) {
            s = DONE.wait(s).unwrap_or_else(PoisonError::into_inner);
        }
        s.trap
    };
    // Qui altri blocchi possono essere ancora in esecuzione: `die` non ritorna,
    // quindi `env` resta valido fino all'uscita del processo.
    if let Some((_, code, pos)) = trap {
        die(code, pos);
    }
}
