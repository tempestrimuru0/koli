//! Programma base di `koli build`: il runtime di koli, già collegato, senza codice
//! utente. `build.rs` lo compila una volta con `rustc`; `koli build` ne copia i byte e
//! vi aggiunge il codice generato, in tre sezioni su Windows e in coda al file su
//! Linux. All'avvio scrive nei posti gli indirizzi del runtime e chiama il programma,
//! come fa `koli run`.

// Del runtime si usa solo ciò che serve a un programma già compilato.
#![allow(dead_code)]

mod builtins;
mod diag;
mod foreign;
mod heap;
mod native;
mod pages;
mod par;
mod runtime;
mod shared;
mod strings;

use std::io::Write;
use std::process::ExitCode;

use shared::{header, STACK};

/// Il programma caricato: l'origine degli indirizzi e le costanti.
struct Loaded {
    base: *const u8,
    constants: *const u8,
}

/// Su Windows le sezioni le ha già caricate il sistema.
#[cfg(windows)]
mod system {
    use super::{shared::CONST_SECTION, Loaded};

    extern "C" {
        /// Definito dal linker: il primo byte dell'immagine caricata.
        static __ImageBase: u8;
    }

    /// # Safety
    /// `at` sta nell'immagine caricata.
    unsafe fn u16_at(at: *const u8) -> usize {
        usize::from(at.cast::<u16>().read_unaligned())
    }

    /// # Safety
    /// Come `u16_at`.
    unsafe fn u32_at(at: *const u8) -> usize {
        at.cast::<u32>().read_unaligned() as usize
    }

    /// L'inizio di una sezione di questo eseguibile, letto dalle sue intestazioni.
    ///
    /// # Safety
    /// `base` è l'immagine PE caricata.
    unsafe fn section(base: *const u8, name: &[u8; 8]) -> Option<*const u8> {
        let pe = base.add(u32_at(base.add(0x3c)));
        let count = u16_at(pe.add(6));
        let table = pe.add(24 + u16_at(pe.add(20)));
        (0..count)
            .map(|i| table.add(40 * i))
            .find(|&s| std::slice::from_raw_parts(s, 8) == name)
            .map(|s| base.add(u32_at(s.add(12))))
    }

    pub fn load() -> Result<Loaded, String> {
        // SAFETY: `__ImageBase` è l'inizio di questa immagine.
        unsafe {
            let base = std::ptr::addr_of!(__ImageBase);
            let constants = section(base, CONST_SECTION).ok_or("invalid executable")?;
            Ok(Loaded { base, constants })
        }
    }
}

/// Su Linux codice e costanti stanno in coda al file (`shared::tail`): si rileggono
/// da `/proc/self/exe` e si mappano. Nessuna pagina è insieme scrivibile ed
/// eseguibile.
#[cfg(not(windows))]
mod system {
    use std::ffi::{c_int, c_void};
    use std::fs::File;
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::FileExt;

    use super::{shared::tail, Loaded};

    extern "C" {
        fn mmap(
            at: *mut c_void,
            len: usize,
            protection: c_int,
            flags: c_int,
            file: c_int,
            offset: i64,
        ) -> *mut c_void;
    }

    const NONE: c_int = 0;
    const READ: c_int = 1;
    const WRITE: c_int = 2;
    const EXEC: c_int = 4;
    const PRIVATE: c_int = 2;
    const FIXED: c_int = 0x10;
    const ANONYMOUS: c_int = 0x20;

    /// # Safety
    /// Con `FIXED`, l'intervallo dato sta in una riserva di questo processo.
    unsafe fn map(
        at: *mut u8,
        len: usize,
        protection: c_int,
        flags: c_int,
        file: c_int,
        offset: usize,
    ) -> Result<*mut u8, String> {
        let got = mmap(at.cast(), len, protection, flags, file, offset as i64);
        // `MAP_FAILED` è -1.
        if got as isize == -1 {
            let e = std::io::Error::last_os_error();
            return Err(format!("cannot load the program ({e})"));
        }
        Ok(got.cast())
    }

    pub fn load() -> Result<Loaded, String> {
        let unreadable = |e| format!("cannot read /proc/self/exe ({e})");
        let invalid = || {
            "invalid executable: the program in it is missing or damaged \
             (was the file truncated or stripped?)"
                .to_string()
        };
        let file = File::open("/proc/self/exe").map_err(unreadable)?;
        let len = file.metadata().map_err(unreadable)?.len();
        let mut bytes = [0; tail::WORDS * 8];
        let start = len.checked_sub(bytes.len() as u64).ok_or_else(invalid)?;
        file.read_exact_at(&mut bytes, start).map_err(unreadable)?;
        let mut words = [0; tail::WORDS];
        for (word, chunk) in words.iter_mut().zip(bytes.as_chunks::<8>().0) {
            *word = u64::from_le_bytes(*chunk) as usize;
        }
        let [payload, constants, slots, end, magic] = words;
        let aligned = |v: usize| v.is_multiple_of(tail::PAGE);
        let whole = magic as u64 == tail::MAGIC
            && [payload, constants, slots, end].into_iter().all(aligned)
            && 0 < constants
            && constants < slots
            && slots < end
            && payload
                .checked_add(constants)
                .is_some_and(|v| (v as u64) < start);
        if !whole {
            return Err(invalid());
        }
        let fd = file.as_raw_fd();
        // SAFETY: prima si riserva lo spazio, poi ogni parte va al suo posto lì dentro.
        unsafe {
            let base = map(std::ptr::null_mut(), end, NONE, PRIVATE | ANONYMOUS, -1, 0)?;
            map(base, constants, READ | EXEC, PRIVATE | FIXED, fd, payload)?;
            let at = base.add(constants);
            let flags = PRIVATE | FIXED;
            map(at, slots - constants, READ, flags, fd, payload + constants)?;
            let flags = PRIVATE | FIXED | ANONYMOUS;
            map(base.add(slots), end - slots, READ | WRITE, flags, -1, 0)?;
            Ok(Loaded {
                base,
                constants: at,
            })
        }
    }
}

fn main() -> ExitCode {
    let loaded = match system::load() {
        Ok(loaded) => loaded,
        Err(e) => {
            eprintln!("koli: {e}");
            return ExitCode::from(1);
        }
    };
    // SAFETY: il programma caricato l'ha scritto `koli build`, con il formato di `shared`.
    let entry = unsafe {
        let base = loaded.base;
        let found = Some(loaded.constants.cast::<[u64; header::WORDS]>().read())
            .filter(|h| h[0] == header::MAGIC);
        let symbols = shared::runtime_symbols();
        let Some(h) = found.filter(|h| h[header::SLOT_COUNT] == symbols.len() as u64 + 1) else {
            eprintln!("koli: invalid executable");
            return ExitCode::from(1);
        };
        let at = |word: usize| base.add(h[word] as usize);
        let text = |word: usize, len: usize| {
            let bytes = std::slice::from_raw_parts(at(word), h[len] as usize);
            std::str::from_utf8(bytes).unwrap_or("?")
        };
        runtime::set_source(
            text(header::FILE, header::FILE_LEN),
            text(header::SOURCE, header::SOURCE_LEN),
        );
        let slots = at(header::SLOTS) as *mut u64;
        for (i, (_, address)) in symbols.iter().enumerate() {
            slots.add(i).write(*address as u64);
        }
        let types = std::slice::from_raw_parts(at(header::TYPES_AT), h[header::TYPES_LEN] as usize);
        let Some(descs) = heap::decode(types) else {
            eprintln!("koli: invalid executable");
            return ExitCode::from(1);
        };
        // La tabella serve finché il programma gira, anche ai thread di un `par for`.
        slots.add(symbols.len()).write(descs.leak().as_ptr() as u64);
        std::mem::transmute::<*const u8, extern "C" fn()>(at(header::ENTRY))
    };
    let args = std::env::args_os().skip(1);
    runtime::set_args(args.map(|a| a.to_string_lossy().into_owned()).collect());
    par::configure(None, STACK);
    let worker = std::thread::Builder::new()
        .stack_size(STACK)
        .spawn(move || {
            entry();
            let _ = std::io::stdout().flush();
        });
    match worker.map(std::thread::JoinHandle::join) {
        Ok(Ok(())) => ExitCode::SUCCESS,
        _ => {
            eprintln!("koli: internal error");
            ExitCode::from(1)
        }
    }
}
