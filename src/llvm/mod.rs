//! Il secondo motore: dall'albero tipizzato al testo di LLVM IR, poi ottimizzazione,
//! codice macchina e collegamento nel processo, tutto dentro la libreria di LLVM.
//! Semantica, runtime e indirizzi sono gli stessi del motore Cranelift.

mod api;
mod clif;
mod coff;
mod elf;

use std::ffi::{c_char, c_void, CStr, CString};
use std::path::PathBuf;

use crate::builtins::*;
use crate::check::TProgram;
use crate::codegen;
use crate::foreign::koli_extern;
use crate::heap::{koli_alloc, koli_copy, koli_free};
use crate::native::koli_math;
use crate::par::{koli_par, koli_split};
use crate::pe::Object;
use crate::runtime::*;
use crate::strings::*;
use api::{Api, Ptr, Str, Symbol};

pub use api::system::cycles;

const TRIPLE: &CStr = if cfg!(windows) {
    c"x86_64-pc-windows-msvc"
} else {
    c"x86_64-unknown-linux-gnu"
};

/// `LLVMRelocMode`. Su Windows quella predefinita è già relativa; su Linux va
/// chiesta, o il codice avrebbe indirizzi a 32 bit che in memoria non ci stanno.
const RELOC: i32 = if cfg!(windows) { 0 } else { 2 };

/// Chiamate che LLVM introduce da sé: blocchi di memoria (su Linux anche `bcmp`),
/// e su Windows le sonde dello stack.
const SUPPORT: &[&CStr] = if cfg!(windows) {
    &[c"__chkstk", c"memset", c"memcpy", c"memmove", c"memcmp"]
} else {
    &[c"memset", c"memcpy", c"memmove", c"memcmp", c"bcmp"]
};

pub struct Options {
    /// Con `--no-opt` niente scorciatoie di koli e nessuna ottimizzazione di LLVM.
    pub opt: bool,
    /// Il nome di una CPU di LLVM, o `native` per quella presente.
    pub cpu: String,
    /// Prefisso dei file `.ll`, `.opt.ll` e `.s` da scrivere, per capire il codice.
    pub emit: Option<PathBuf>,
}

/// Le funzioni del runtime: nome, indirizzo, tipo di ritorno, parametri e attributi.
///
/// `noalias` sul ritorno: il blocco è nuovo; `koli_push` invece può ridare lo stesso.
/// `captures(none)`: dopo la chiamata il runtime non conserva il puntatore. Non su
/// `koli_free` in `koli run --check-memory` no: il blocco liberato resta in quarantena.
fn runtime() -> Vec<(
    &'static str,
    *const u8,
    &'static str,
    &'static str,
    &'static str,
)> {
    const READS: &str = "nounwind willreturn memory(read)";
    vec![
        (
            "koli_trap",
            koli_trap as *const u8,
            "void",
            "i64, i64",
            "cold noreturn nounwind",
        ),
        (
            "koli_alloc",
            koli_alloc as *const u8,
            "noalias nonnull ptr",
            "i64, i64, i64, ptr readonly captures(none), i64",
            "",
        ),
        (
            "koli_copy",
            koli_copy as *const u8,
            "noalias nonnull ptr",
            "ptr readonly captures(none), i64, i64, i64, i64",
            "",
        ),
        (
            "koli_new",
            koli_new as *const u8,
            "noalias nonnull ptr",
            "i64, i64, i64",
            "",
        ),
        (
            "koli_count_true",
            koli_count_true as *const u8,
            "i64",
            "ptr readonly captures(none), i64",
            "willreturn memory(argmem: read)",
        ),
        (
            "koli_push",
            koli_push as *const u8,
            "nonnull ptr",
            "ptr, i64, i64, ptr readonly captures(none), i64",
            "",
        ),
        (
            "koli_free",
            koli_free as *const u8,
            "void",
            "ptr captures(none), i64, i64, i64",
            "",
        ),
        (
            "koli_print_i64",
            koli_print_i64 as *const u8,
            "void",
            "i64",
            "",
        ),
        (
            "koli_print_f64",
            koli_print_f64 as *const u8,
            "void",
            "double",
            "",
        ),
        (
            "koli_print_bool",
            koli_print_bool as *const u8,
            "void",
            "i64",
            "",
        ),
        (
            "koli_print_str",
            koli_print_str as *const u8,
            "void",
            "i64, i64",
            "",
        ),
        (
            "koli_print_many",
            koli_print_many as *const u8,
            "void",
            "ptr readonly captures(none), i64",
            "",
        ),
        (
            "koli_split",
            koli_split as *const u8,
            "i64",
            "i64, i64, i64, i64, i64",
            "",
        ),
        (
            "koli_par",
            koli_par as *const u8,
            "void",
            "ptr, i64, ptr",
            "",
        ),
        (
            "koli_retain",
            koli_retain as *const u8,
            "void",
            "i64, i64",
            "",
        ),
        (
            "koli_release",
            koli_release as *const u8,
            "void",
            "i64, i64",
            "",
        ),
        (
            "koli_concat",
            koli_concat as *const u8,
            "void",
            "ptr readonly captures(none), i64, i64, ptr writeonly captures(none)",
            "",
        ),
        (
            "koli_append",
            koli_append as *const u8,
            "void",
            "i64, i64, ptr readonly captures(none), i64, i64, ptr writeonly captures(none)",
            "",
        ),
        (
            "koli_append_slice",
            koli_append_slice as *const u8,
            "void",
            "i64, i64, i64, i64, i64, i64, i64, ptr writeonly captures(none)",
            "",
        ),
        (
            "koli_str_cmp",
            koli_str_cmp as *const u8,
            "i64",
            "i64, i64, i64, i64",
            READS,
        ),
        (
            "koli_slice",
            koli_slice as *const u8,
            "void",
            "i64, i64, i64, i64, i64, ptr writeonly captures(none)",
            "",
        ),
        (
            "koli_to_str_i64",
            koli_to_str_i64 as *const u8,
            "void",
            "i64, i64, ptr writeonly captures(none)",
            "",
        ),
        (
            "koli_to_str_f64",
            koli_to_str_f64 as *const u8,
            "void",
            "double, i64, ptr writeonly captures(none)",
            "",
        ),
        (
            "koli_to_str_bool",
            koli_to_str_bool as *const u8,
            "void",
            "i64, i64, ptr writeonly captures(none)",
            "",
        ),
        (
            "koli_parse_i64",
            koli_parse_i64 as *const u8,
            "i64",
            "i64, i64, i64",
            "",
        ),
        (
            "koli_parse_f64",
            koli_parse_f64 as *const u8,
            "double",
            "i64, i64, double",
            "",
        ),
        (
            "koli_read_input",
            koli_read_input as *const u8,
            "void",
            "i64, ptr writeonly captures(none)",
            "",
        ),
        (
            "koli_str_split",
            koli_str_split as *const u8,
            "ptr",
            "i64, i64, i64, i64, ptr captures(none), i64",
            "",
        ),
        (
            "koli_sort",
            koli_sort as *const u8,
            "void",
            "ptr captures(none), i64, i64",
            "",
        ),
        (
            "koli_index_of",
            koli_index_of as *const u8,
            "i64",
            "ptr readonly captures(none), i64, i64, i64, i64",
            "",
        ),
        (
            "koli_is_i64",
            koli_is_i64 as *const u8,
            "i64",
            "i64, i64",
            "",
        ),
        (
            "koli_is_f64",
            koli_is_f64 as *const u8,
            "i64",
            "i64, i64",
            "",
        ),
        (
            "koli_fields",
            koli_fields as *const u8,
            "ptr",
            "i64, i64, ptr captures(none), i64",
            "",
        ),
        (
            "koli_split_start",
            koli_split_start as *const u8,
            "ptr",
            "i64, i64, i64, i64, i64",
            "",
        ),
        (
            "koli_fields_start",
            koli_fields_start as *const u8,
            "ptr",
            "i64, i64, i64",
            "",
        ),
        (
            "koli_split_count",
            koli_split_count as *const u8,
            "i64",
            "i64, i64, i64, i64, i64",
            "",
        ),
        (
            "koli_fields_count",
            koli_fields_count as *const u8,
            "i64",
            "i64, i64",
            "",
        ),
        (
            "koli_split_next",
            koli_split_next as *const u8,
            "i64",
            "ptr captures(none), i64, i64",
            "",
        ),
        (
            "koli_fields_next",
            koli_fields_next as *const u8,
            "i64",
            "ptr captures(none), i64, i64",
            "",
        ),
        (
            "koli_fields_into",
            koli_fields_into as *const u8,
            "ptr",
            "i64, i64, ptr, ptr captures(none), i64",
            "",
        ),
        (
            "koli_fields_free",
            koli_fields_free as *const u8,
            "void",
            "ptr, i64, ptr",
            "",
        ),
        (
            "koli_trim",
            koli_trim as *const u8,
            "void",
            "i64, i64, i64, ptr writeonly captures(none)",
            "",
        ),
        (
            "koli_starts_with",
            koli_starts_with as *const u8,
            "i64",
            "i64, i64, i64, i64",
            "",
        ),
        (
            "koli_ends_with",
            koli_ends_with as *const u8,
            "i64",
            "i64, i64, i64, i64",
            "",
        ),
        (
            "koli_chr",
            koli_chr as *const u8,
            "void",
            "i64, i64, ptr writeonly captures(none)",
            "",
        ),
        (
            "koli_join",
            koli_join as *const u8,
            "void",
            "ptr readonly captures(none), i64, i64, i64, i64, i64, ptr writeonly captures(none)",
            "",
        ),
        (
            "koli_extern",
            koli_extern as *const u8,
            "void",
            "i64, i64, i64, ptr captures(none), ptr captures(none), i64",
            "",
        ),
        (
            "koli_math",
            koli_math as *const u8,
            "double",
            "i64, double, double",
            "willreturn memory(none)",
        ),
        (
            "koli_hash",
            koli_hash as *const u8,
            "i64",
            "i64, i64, i64",
            "",
        ),
        (
            "koli_find",
            koli_find as *const u8,
            "i64",
            "i64, i64, i64, i64",
            "",
        ),
        (
            "koli_panic",
            koli_panic as *const u8,
            "void",
            "i64, i64, i64",
            "noreturn cold",
        ),
        (
            "koli_fail",
            koli_fail as *const u8,
            "void",
            "i64, i64",
            "noreturn cold",
        ),
        (
            "koli_all_in",
            koli_all_in as *const u8,
            "i64",
            "i64, i64, i64, i64, i64, i64",
            "",
        ),
    ]
}

/// Il modulo completo in forma testuale.
fn module(p: &TProgram, opt: bool, exe: bool) -> Result<String, String> {
    let mut out = format!("target triple = \"{}\"\n", TRIPLE.to_str().expect("testo"));
    for (name, _, ret, params, attributes) in runtime() {
        // Senza l'attributo LLVM suppone che gli array liberati si raggiungano
        // ancora, e non porta più le letture fuori dai cicli: lo si toglie solo
        // quando è falso. Un eseguibile non ha la quarantena.
        let params = if name == "koli_free" && !exe && checking() {
            "ptr, i64, i64, i64"
        } else {
            params
        };
        out += &format!("declare {ret} @{name}({params}) nounwind {attributes}\n");
    }
    if exe {
        // Su Linux, senza `dso_local` la lettura passerebbe da una tabella in più.
        let local = if cfg!(windows) { "" } else { "dso_local " };
        out += &format!("@koli_types = external {local}global i64\n");
    }
    Ok(out + &clif::program(p, opt, exe)?)
}

pub struct Jit {
    entry: u64,
}

impl Jit {
    pub fn run(self) {
        // SAFETY: `entry` non ha argomenti né ritorni, e il codice resta in memoria
        // fino alla fine del processo: il JIT non si libera mai.
        let f: extern "C" fn() =
            unsafe { std::mem::transmute(self.entry as usize as *const c_void) };
        f();
    }
}

/// Un errore irrimediabile dentro LLVM: senza questo il processo si interromperebbe.
extern "C" fn fatal(message: Str) {
    // SAFETY: LLVM passa una stringa terminata da zero.
    let text = unsafe { CStr::from_ptr(message) }.to_string_lossy();
    eprintln!("koli: internal LLVM error: {text}");
    std::process::exit(1);
}

extern "C" fn linker(ctx: Ptr, session: Ptr, _: Str) -> Ptr {
    // SAFETY: `ctx` è l'`Api` di chi crea il JIT, viva durante la chiamata. Le sezioni
    // si riservano insieme: i riferimenti a 32 bit fra loro restano validi.
    unsafe {
        let api = &*ctx.cast::<Api>();
        (api.OrcCreateRTDyldObjectLinkingLayerWithSectionMemoryManagerReserveAlloc)(session, 1)
    }
}

/// # Safety
/// `s` è nullo o una stringa terminata da zero.
unsafe fn owned(s: *const c_char) -> String {
    if s.is_null() {
        return "no details".into();
    }
    CStr::from_ptr(s).to_string_lossy().into_owned()
}

impl Api {
    /// # Safety
    /// `error` viene da una funzione di LLVM che ritorna un errore, o è nullo.
    unsafe fn check(&self, what: &str, error: Ptr) -> Result<(), String> {
        if error.is_null() {
            return Ok(());
        }
        Err(format!(
            "LLVM, {what}: {}",
            owned((self.GetErrorMessage)(error))
        ))
    }

    /// Oggetto (1) o testo assembly (0) del modulo.
    ///
    /// # Safety
    /// `tm` e `m` sono validi.
    unsafe fn emit(&self, tm: Ptr, m: Ptr, kind: i32) -> Result<Ptr, String> {
        let (mut message, mut out) = (std::ptr::null_mut(), std::ptr::null_mut());
        if (self.TargetMachineEmitToMemoryBuffer)(tm, m, kind, &mut message, &mut out) != 0 {
            return Err(format!("LLVM, machine code: {}", owned(message)));
        }
        Ok(out)
    }
}

/// L'errore è un messaggio per l'utente: LLVM che manca, o un difetto di koli.
pub fn compile(p: &TProgram, o: &Options) -> Result<Jit, String> {
    let api = api::load()?;
    // SAFETY: `object` è appena stato prodotto da `object_code`.
    unsafe {
        let object = object_code(&api, p, o, false)?;
        link(&api, object)
    }
}

/// Il secondo motore per `koli build`, se LLVM c'è.
pub struct Exe {
    api: Box<Api>,
}

pub fn for_exe() -> Result<Exe, String> {
    Ok(Exe {
        api: Box::new(api::load()?),
    })
}

impl Exe {
    /// Il codice di un eseguibile, per un processore x86-64 qualsiasi.
    pub fn emit(&self, p: &TProgram, emit: Option<PathBuf>) -> Result<Object, String> {
        let o = Options {
            opt: true,
            cpu: std::env::var("KOLI_CPU").unwrap_or("x86-64".into()),
            emit,
        };
        // SAFETY: il buffer viene da `object_code` e resta vivo mentre lo si legge.
        let object = unsafe {
            let buffer = object_code(&self.api, p, &o, true)?;
            let bytes = std::slice::from_raw_parts(
                (self.api.GetBufferStart)(buffer).cast::<u8>(),
                (self.api.GetBufferSize)(buffer),
            );
            let types = codegen::encoded_types(p);
            if cfg!(windows) {
                coff::object(bytes, types)?
            } else {
                elf::object(bytes, types)?
            }
        };
        Ok(object)
    }
}

/// Il file oggetto del programma, in un buffer di LLVM.
///
/// # Safety
/// `api` è la libreria caricata.
unsafe fn object_code(api: &Api, p: &TProgram, o: &Options, exe: bool) -> Result<Ptr, String> {
    let text = module(p, o.opt, exe)?;
    let write = |extension: &str, bytes: &[u8]| {
        o.emit.as_ref().map_or(Ok(()), |path| {
            let path = path.with_extension(extension);
            std::fs::write(&path, bytes).map_err(|e| format!("{}: {e}", path.display()))
        })
    };
    write("ll", text.as_bytes())?;
    (api.InstallFatalErrorHandler)(fatal);
    // Le opzioni si leggono una volta per processo, che o esegue o scrive un eseguibile.
    static OPTIONS: std::sync::Once = std::sync::Once::new();
    OPTIONS.call_once(|| {
        // Un salto a cavallo di 32 byte resta fuori dalla cache delle istruzioni decodificate
        // (Intel), e i controlli di koli sono tutti salti: LLVM li sposta con riempitivi.
        let mut argv = vec![
            c"koli".as_ptr(),
            c"-x86-branches-within-32B-boundaries".as_ptr(),
        ];
        if exe {
            // Una tabella di valori presa da uno `switch` può contenere indirizzi di
            // letterali, che andrebbero riposizionati al caricamento. Le tabelle di
            // salto, relative, restano.
            argv.push(c"-switch-to-lookup=false".as_ptr());
        }
        (api.ParseCommandLineOptions)(argv.len() as i32, argv.as_ptr(), c"".as_ptr());
    });
    (api.InitializeX86TargetInfo)();
    (api.InitializeX86Target)();
    (api.InitializeX86TargetMC)();
    (api.InitializeX86AsmPrinter)();

    let context = (api.ContextCreate)();
    let buffer = (api.CreateMemoryBufferWithMemoryRangeCopy)(
        text.as_ptr().cast(),
        text.len(),
        c"koli".as_ptr(),
    );
    let (mut m, mut message) = (std::ptr::null_mut(), std::ptr::null_mut());
    if (api.ParseIRInContext)(context, buffer, &mut m, &mut message) != 0 {
        return Err(format!("LLVM, reading the IR: {}", owned(message)));
    }
    if (api.VerifyModule)(m, 2, &mut message) != 0 {
        return Err(format!("LLVM, invalid IR: {}", owned(message)));
    }
    let mut target = std::ptr::null_mut();
    if (api.GetTargetFromTriple)(TRIPLE.as_ptr(), &mut target, &mut message) != 0 {
        return Err(format!("LLVM, processor: {}", owned(message)));
    }
    let (cpu, features) = if o.cpu == "native" {
        (
            CStr::from_ptr((api.GetHostCPUName)()).to_owned(),
            CStr::from_ptr((api.GetHostCPUFeatures)()).to_owned(),
        )
    } else {
        let cpu = CString::new(o.cpu.as_str()).map_err(|e| e.to_string())?;
        (cpu, CString::default())
    };
    // Livello 3; modello di codice predefinito.
    let level = if o.opt { 3 } else { 0 };
    let tm = (api.CreateTargetMachine)(
        target,
        TRIPLE.as_ptr(),
        cpu.as_ptr(),
        features.as_ptr(),
        level,
        RELOC,
        0,
    );
    let passes = if o.opt {
        c"default<O3>"
    } else {
        c"default<O0>"
    };
    let options = (api.CreatePassBuilderOptions)();
    api.check(
        "optimization",
        (api.RunPasses)(m, passes.as_ptr(), tm, options),
    )?;
    if o.emit.is_some() {
        write("opt.ll", owned((api.PrintModuleToString)(m)).as_bytes())?;
        let asm = api.emit(tm, m, 0)?;
        let bytes = std::slice::from_raw_parts(
            (api.GetBufferStart)(asm).cast::<u8>(),
            (api.GetBufferSize)(asm),
        );
        write("s", bytes)?;
    }
    api.emit(tm, m, 1)
}

/// Collega l'oggetto nel processo.
///
/// # Safety
/// `object` è un oggetto prodotto da LLVM, che qui viene ceduto.
unsafe fn link(api: &Api, object: Ptr) -> Result<Jit, String> {
    let builder = (api.OrcCreateLLJITBuilder)();
    let ctx = std::ptr::from_ref(api).cast_mut().cast();
    (api.OrcLLJITBuilderSetObjectLinkingLayerCreator)(builder, linker, ctx);
    let mut jit = std::ptr::null_mut();
    api.check("JIT start", (api.OrcCreateLLJIT)(&mut jit, builder))?;
    let library = (api.OrcLLJITGetMainJITDylib)(jit);

    let mut known: Vec<(CString, *const u8)> = runtime()
        .into_iter()
        .map(|(name, address, ..)| (CString::new(name).expect("nome"), address))
        .collect();
    for &name in SUPPORT {
        let address = api::system::support(name)
            .ok_or_else(|| format!("{} is missing in the system", name.to_string_lossy()))?;
        known.push((name.to_owned(), address.cast_const().cast()));
    }
    let symbols: Vec<Symbol> = known
        .iter()
        .map(|(name, address)| Symbol {
            name: (api.OrcLLJITMangleAndIntern)(jit, name.as_ptr()),
            address: *address as u64,
            generic_flags: 1,
            target_flags: 0,
        })
        .collect();
    let unit = (api.OrcAbsoluteSymbols)(symbols.as_ptr(), symbols.len());
    api.check("symbols", (api.OrcJITDylibDefine)(library, unit))?;
    api.check("linking", (api.OrcLLJITAddObjectFile)(jit, library, object))?;
    let mut entry = 0;
    api.check(
        "linking",
        (api.OrcLLJITLookup)(jit, &mut entry, c"entry".as_ptr()),
    )?;
    Ok(Jit { entry })
}
