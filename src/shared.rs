//! Ciò che `koli` e il programma base di `koli build` devono avere uguale.

use std::ffi::{c_int, c_void};

use crate::builtins::*;
use crate::foreign::koli_extern;
use crate::heap::{koli_alloc, koli_copy, koli_free};
use crate::native::koli_math;
use crate::par::{koli_par, koli_split};
use crate::runtime::*;
use crate::strings::*;

extern "C" {
    fn memcpy(to: *mut c_void, from: *const c_void, n: usize) -> *mut c_void;
    fn memmove(to: *mut c_void, from: *const c_void, n: usize) -> *mut c_void;
    fn memset(to: *mut c_void, byte: c_int, n: usize) -> *mut c_void;
    fn memcmp(a: *const c_void, b: *const c_void, n: usize) -> c_int;
    #[cfg(windows)]
    fn __chkstk();
}

/// Solo Windows tocca lo stack con una funzione: altrove nessuno la chiama, ma il
/// nome resta, così la tabella dei simboli è la stessa.
#[cfg(not(windows))]
unsafe extern "C" fn __chkstk() {}

/// Spazio per la ricorsione del compilatore e del programma eseguito.
pub const STACK: usize = 64 << 20;

/// Sezioni che `koli build` aggiunge al programma base, con il nome di 8 byte del PE.
pub const CODE_SECTION: &[u8; 8] = b".ktext\0\0";
pub const CONST_SECTION: &[u8; 8] = b".krdata\0";
pub const DATA_SECTION: &[u8; 8] = b".kdata\0\0";

/// L'intestazione all'inizio di `.krdata`: parole di 8 byte, indirizzi relativi all'origine
/// scelta da `koli build`. Aggiungere risorse all'eseguibile (un'icona) può spostare insieme
/// le tre sezioni: l'origine si ricava da `CONSTANTS`, non dall'inizio dell'immagine.
pub mod header {
    pub const MAGIC: u64 = u64::from_le_bytes(*b"koliexe2");
    /// Funzione da chiamare per eseguire il programma.
    pub const ENTRY: usize = 1;
    /// Posti, in `.kdata`, per gli indirizzi delle funzioni del runtime.
    pub const SLOTS: usize = 2;
    pub const SLOT_COUNT: usize = 3;
    /// Nome del file e sagoma del sorgente, per la posizione dei trap.
    pub const FILE: usize = 4;
    pub const FILE_LEN: usize = 5;
    pub const SOURCE: usize = 6;
    pub const SOURCE_LEN: usize = 7;
    /// I descrittori dei tipi, da cui il programma base costruisce la tabella.
    pub const TYPES_AT: usize = 8;
    pub const TYPES_LEN: usize = 9;
    /// L'indirizzo di questa stessa intestazione.
    pub const CONSTANTS: usize = 10;
    pub const WORDS: usize = 11;
}

/// Su Linux codice e costanti non sono sezioni dell'ELF: stanno in coda al programma
/// base, che se li mappa da sé. Gli ultimi byte del file sono parole di 8 byte che
/// dicono dove: l'inizio nel file, poi le distanze da lì di costanti, posti e fine.
pub mod tail {
    pub const MAGIC: u64 = u64::from_le_bytes(*b"koliend1");
    /// Ogni blocco comincia a un multiplo della pagina di x86-64.
    pub const PAGE: usize = 4096;
    pub const PAYLOAD: usize = 0;
    pub const CONSTANTS: usize = 1;
    pub const SLOTS: usize = 2;
    pub const END: usize = 3;
    pub const MAGIC_WORD: usize = 4;
    pub const WORDS: usize = 5;
}

/// Il simbolo della tabella dei tipi: non è una funzione, e il suo posto in `.kdata`
/// segue quelli del runtime.
pub const TYPES: &str = "koli_types";

/// Le funzioni che il codice generato chiama. L'ordine è quello dei posti in `.kdata`.
pub fn runtime_symbols() -> Vec<(&'static str, *const u8)> {
    macro_rules! table {
        ($($name:ident),* $(,)?) => {
            vec![$((stringify!($name), $name as *const u8)),*]
        };
    }
    table!(
        koli_trap,
        koli_alloc,
        koli_copy,
        koli_push,
        koli_free,
        koli_print_i64,
        koli_print_f64,
        koli_print_bool,
        koli_split,
        koli_par,
        koli_retain,
        koli_release,
        koli_concat,
        koli_append,
        koli_append_slice,
        koli_str_cmp,
        koli_slice,
        koli_to_str_i64,
        koli_to_str_f64,
        koli_to_str_bool,
        koli_parse_i64,
        koli_parse_f64,
        koli_read_input,
        koli_print_str,
        koli_count_simd,
        koli_count_true,
        koli_new,
        koli_str_split,
        koli_sort,
        koli_index_of,
        koli_print_many,
        koli_is_i64,
        koli_is_f64,
        koli_fields,
        koli_split_start,
        koli_fields_start,
        koli_split_next,
        koli_split_count,
        koli_fields_count,
        koli_fields_next,
        koli_fields_into,
        koli_fields_free,
        koli_trim,
        koli_starts_with,
        koli_ends_with,
        koli_chr,
        koli_join,
        koli_all_in,
        koli_find,
        koli_panic,
        koli_fail,
        koli_extern,
        koli_math,
        koli_hash,
        // Chiamate che LLVM introduce da sé nel codice di un eseguibile.
        memcpy,
        memmove,
        memset,
        memcmp,
        __chkstk,
    )
}
