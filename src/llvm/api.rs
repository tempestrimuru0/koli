//! Le funzioni C di LLVM che servono, caricate da `LLVM-C.dll` (su Linux
//! `libLLVM.so`) solo quando servono: senza LLVM installato il resto di koli
//! funziona lo stesso.

use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::path::{Path, PathBuf};

pub type Ptr = *mut c_void;
pub type Str = *const c_char;
/// Crea il livello che collega gli oggetti nel processo.
pub type Linker = extern "C" fn(ctx: Ptr, session: Ptr, triple: Str) -> Ptr;

/// Un simbolo del processo: nome, indirizzo e attributi (1 = esportato).
#[repr(C)]
pub struct Symbol {
    pub name: Ptr,
    pub address: u64,
    pub generic_flags: u8,
    pub target_flags: u8,
}

macro_rules! api {
    ($($name:ident($($arg:ty),*) $(-> $ret:ty)?;)*) => {
        #[allow(non_snake_case)]
        pub struct Api { $(pub $name: unsafe extern "C" fn($($arg),*) $(-> $ret)?,)* }

        impl Api {
            fn from(find: impl Fn(&CStr) -> Option<Ptr>) -> Result<Api, String> {
                Ok(Api { $($name: {
                    let name = CString::new(concat!("LLVM", stringify!($name))).expect("nome");
                    let f = find(&name)
                        .ok_or_else(|| format!("the function {} is missing", name.to_string_lossy()))?;
                    // SAFETY: la firma è quella dichiarata nell'API C di LLVM 23.
                    unsafe { std::mem::transmute::<Ptr, unsafe extern "C" fn($($arg),*) $(-> $ret)?>(f) }
                },)* })
            }
        }
    };
}

api! {
    GetVersion(*mut u32, *mut u32, *mut u32);
    InstallFatalErrorHandler(extern "C" fn(Str));
    ParseCommandLineOptions(c_int, *const Str, Str);
    InitializeX86TargetInfo();
    InitializeX86Target();
    InitializeX86TargetMC();
    InitializeX86AsmPrinter();
    GetErrorMessage(Ptr) -> *mut c_char;
    GetHostCPUName() -> *mut c_char;
    GetHostCPUFeatures() -> *mut c_char;
    ContextCreate() -> Ptr;
    CreateMemoryBufferWithMemoryRangeCopy(Str, usize, Str) -> Ptr;
    GetBufferStart(Ptr) -> Str;
    GetBufferSize(Ptr) -> usize;
    ParseIRInContext(Ptr, Ptr, *mut Ptr, *mut *mut c_char) -> c_int;
    VerifyModule(Ptr, c_int, *mut *mut c_char) -> c_int;
    PrintModuleToString(Ptr) -> *mut c_char;
    GetTargetFromTriple(Str, *mut Ptr, *mut *mut c_char) -> c_int;
    CreateTargetMachine(Ptr, Str, Str, Str, c_int, c_int, c_int) -> Ptr;
    CreatePassBuilderOptions() -> Ptr;
    RunPasses(Ptr, Str, Ptr, Ptr) -> Ptr;
    TargetMachineEmitToMemoryBuffer(Ptr, Ptr, c_int, *mut *mut c_char, *mut Ptr) -> c_int;
    OrcCreateLLJITBuilder() -> Ptr;
    OrcLLJITBuilderSetObjectLinkingLayerCreator(Ptr, Linker, Ptr);
    OrcCreateRTDyldObjectLinkingLayerWithSectionMemoryManagerReserveAlloc(Ptr, c_int) -> Ptr;
    OrcCreateLLJIT(*mut Ptr, Ptr) -> Ptr;
    OrcLLJITGetMainJITDylib(Ptr) -> Ptr;
    OrcLLJITMangleAndIntern(Ptr, Str) -> Ptr;
    OrcAbsoluteSymbols(*const Symbol, usize) -> Ptr;
    OrcJITDylibDefine(Ptr, Ptr) -> Ptr;
    OrcLLJITAddObjectFile(Ptr, Ptr, Ptr) -> Ptr;
    OrcLLJITLookup(Ptr, *mut u64, Str) -> Ptr;
}

/// La versione di cui sono state provate la forma testuale dell'IR e l'API C.
const MAJOR: u32 = 23;

/// Dove cercare: `KOLI_LLVM`, se c'è, altrimenti l'installazione ufficiale. Su Linux
/// un nome senza cartelle lo cerca il caricatore di sistema.
fn libraries() -> Vec<PathBuf> {
    if let Some(p) = std::env::var_os("KOLI_LLVM") {
        return vec![PathBuf::from(p)];
    }
    if cfg!(windows) {
        let programs =
            std::env::var_os("ProgramFiles").unwrap_or_else(|| "C:/Program Files".into());
        return vec![Path::new(&programs).join("LLVM/bin/LLVM-C.dll")];
    }
    vec![
        format!("/usr/lib/llvm-{MAJOR}/lib/{SHARED}").into(),
        SHARED.into(),
    ]
}

const SHARED: &str = "libLLVM.so.23.1";

/// Come rimediare quando LLVM manca.
fn help() -> String {
    if cfg!(windows) {
        format!(
            "LLVM {MAJOR} is needed; install it with `winget install LLVM.LLVM`, \
             or set KOLI_LLVM to the path of `LLVM-C.dll`"
        )
    } else {
        format!(
            "LLVM {MAJOR} is needed; install the package `libllvm{MAJOR}` from \
             apt.llvm.org, or set KOLI_LLVM to the path of `{SHARED}`"
        )
    }
}

/// Carica LLVM; l'errore dice cosa manca e come rimediare.
pub fn load() -> Result<Api, String> {
    let help = help();
    let paths = libraries();
    // Un nome senza cartelle non si può controllare prima di caricarlo.
    let bare = |p: &Path| !cfg!(windows) && p.components().count() == 1;
    let found = paths
        .iter()
        .filter(|p| bare(p) || p.is_file())
        .find_map(|p| Some((p, system::open(p)?)));
    let Some((path, module)) = found else {
        let shown = paths[0].display();
        return Err(if paths.iter().any(|p| p.is_file()) {
            format!("{shown} does not load: {help}")
        } else {
            format!("LLVM not found in {shown}: {help}")
        });
    };
    let shown = path.display();
    let api = Api::from(|name| system::find(module, name))
        .map_err(|e| format!("{shown}: {e}: {help}"))?;
    let (mut major, mut minor, mut patch) = (0, 0, 0);
    // SAFETY: tre puntatori validi, come vuole `LLVMGetVersion`.
    unsafe { (api.GetVersion)(&mut major, &mut minor, &mut patch) };
    if major != MAJOR {
        return Err(format!(
            "{shown} is version {major}.{minor}.{patch}: {help}"
        ));
    }
    Ok(api)
}

#[cfg(windows)]
pub mod system {
    use super::*;
    use std::os::windows::ffi::OsStrExt;

    #[link(name = "kernel32", kind = "raw-dylib")]
    extern "system" {
        fn LoadLibraryExW(name: *const u16, file: Ptr, flags: u32) -> Ptr;
        fn GetModuleHandleW(name: *const u16) -> Ptr;
        fn GetProcAddress(module: Ptr, name: Str) -> Ptr;
        fn GetCurrentProcess() -> Ptr;
        fn QueryProcessCycleTime(process: Ptr, cycles: *mut u64) -> c_int;
    }

    /// Le librerie da cui dipende si cercano nella sua cartella.
    const ALTERED_SEARCH_PATH: u32 = 8;

    fn wide(s: &std::ffi::OsStr) -> Vec<u16> {
        s.encode_wide().chain([0]).collect()
    }

    pub fn open(path: &Path) -> Option<Ptr> {
        // Serve un percorso pieno, con le barre di Windows.
        let path = std::path::absolute(path).ok()?;
        // SAFETY: la stringa termina con zero.
        let m = unsafe {
            LoadLibraryExW(
                wide(path.as_os_str()).as_ptr(),
                std::ptr::null_mut(),
                ALTERED_SEARCH_PATH,
            )
        };
        (!m.is_null()).then_some(m)
    }

    pub fn find(module: Ptr, name: &CStr) -> Option<Ptr> {
        // SAFETY: `module` viene da `open` o è una libreria di sistema.
        let f = unsafe { GetProcAddress(module, name.as_ptr()) };
        (!f.is_null()).then_some(f)
    }

    /// Una funzione che LLVM può chiamare di sua iniziativa: sta in `ntdll`.
    pub fn support(name: &CStr) -> Option<Ptr> {
        // SAFETY: `ntdll` è sempre caricata.
        let ntdll = unsafe { GetModuleHandleW(wide("ntdll.dll".as_ref()).as_ptr()) };
        find(ntdll, name)
    }

    /// Tempo di processore di tutti i thread, nelle unità di Windows.
    pub fn cycles() -> u64 {
        let mut n = 0;
        // SAFETY: il puntatore è valido per la durata della chiamata.
        unsafe { QueryProcessCycleTime(GetCurrentProcess(), &mut n) };
        n
    }
}

#[cfg(not(windows))]
pub mod system {
    use super::*;
    use std::os::unix::ffi::OsStrExt;

    // Le firme di `dlopen` e `dlsym` sono quelle di `foreign`: due diverse per lo
    // stesso simbolo sono un errore.
    #[link(name = "dl")]
    extern "C" {
        fn dlopen(name: *const u8, flags: c_int) -> *mut c_void;
        fn dlsym(module: *mut c_void, name: *const u8) -> *const c_void;
    }
    extern "C" {
        fn clock_gettime(clock: c_int, out: *mut [i64; 2]) -> c_int;
    }

    const RTLD_NOW: c_int = 2;
    const CLOCK_PROCESS_CPUTIME_ID: c_int = 2;

    pub fn open(path: &Path) -> Option<Ptr> {
        let name = CString::new(path.as_os_str().as_bytes()).ok()?;
        // SAFETY: la stringa termina con zero.
        let m = unsafe { dlopen(name.as_ptr().cast(), RTLD_NOW) };
        (!m.is_null()).then_some(m)
    }

    pub fn find(module: Ptr, name: &CStr) -> Option<Ptr> {
        // SAFETY: `module` viene da `open`, o è nullo per cercare nel processo.
        let f = unsafe { dlsym(module, name.as_ptr().cast()) };
        (!f.is_null()).then_some(f.cast_mut())
    }

    /// Una funzione che LLVM può chiamare di sua iniziativa: sta nella libreria C.
    pub fn support(name: &CStr) -> Option<Ptr> {
        // `RTLD_DEFAULT`, con glibc, è il puntatore nullo.
        find(std::ptr::null_mut(), name)
    }

    /// Tempo di processore di tutti i thread, in nanosecondi.
    pub fn cycles() -> u64 {
        let mut t = [0i64; 2];
        // SAFETY: `timespec` su x86-64 sono due parole di 64 bit.
        unsafe { clock_gettime(CLOCK_PROCESS_CPUTIME_ID, &mut t) };
        t[0] as u64 * 1_000_000_000 + t[1] as u64
    }
}
