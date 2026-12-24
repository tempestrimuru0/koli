//! Programma base di `koli build`: il runtime di koli, già collegato, senza codice
//! utente. `build.rs` lo compila una volta con `rustc`; `koli build` ne copia i byte e
//! vi aggiunge tre sezioni con il codice generato. All'avvio scrive nei posti di
//! `.kdata` gli indirizzi del runtime e chiama il programma, come fa `koli run`.

// Del runtime si usa solo ciò che serve a un programma già compilato.
#![allow(dead_code)]

mod builtins;
mod diag;
mod foreign;
mod heap;
mod native;
mod par;
mod runtime;
mod shared;
mod strings;

use std::io::Write;
use std::process::ExitCode;

use shared::{header, CONST_SECTION, STACK};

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

fn main() -> ExitCode {
    // SAFETY: le sezioni le ha scritte `koli build`, con il formato di `shared`.
    let entry = unsafe {
        let base = std::ptr::addr_of!(__ImageBase);
        let found = section(base, CONST_SECTION)
            .map(|s| s.cast::<[u64; header::WORDS]>().read())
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
