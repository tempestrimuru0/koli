//! `koli build`: genera il codice per un eseguibile (`.exe` su Windows, ELF su Linux)
//! e lo scrive senza lasciare file a metà.

use std::hash::{Hash, Hasher};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::check::TProgram;
use crate::llvm;

/// Il programma base compilato da `build.rs`: il runtime senza codice utente.
const STUB: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/stub.exe"));

/// Controlli sul file di uscita che non richiedono di compilare.
pub fn check_output(source: &str, out: &str) -> Result<(), String> {
    let path = Path::new(out);
    // Così un errore di battitura non può sovrascrivere un sorgente.
    let extension = |name: &str| {
        path.extension()
            .is_some_and(|e| e.eq_ignore_ascii_case(name))
    };
    if cfg!(windows) && !extension("exe") {
        return Err(format!("{out}: the output file must end in .exe"));
    }
    // Su Linux un eseguibile non ha estensione: si rifiuta solo quella dei sorgenti.
    if !cfg!(windows) && extension("koli") {
        return Err(format!("{out}: the output file cannot end in .koli"));
    }
    if path.is_dir() {
        return Err(format!("{out}: is a folder"));
    }
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        if !parent.is_dir() {
            return Err(format!("{out}: the destination folder does not exist"));
        }
    }
    let same = std::fs::canonicalize(out)
        .ok()
        .zip(std::fs::canonicalize(source).ok())
        .is_some_and(|(a, b)| a == b);
    if same {
        return Err(format!("{out}: the output is the same file as the source"));
    }
    Ok(())
}

/// L'eseguibile del programma, in memoria: con LLVM se c'è, altrimenti Cranelift.
pub fn executable(
    program: &TProgram,
    file: &str,
    src: &str,
    llvm: Option<&llvm::Exe>,
    emit: Option<PathBuf>,
) -> Result<Vec<u8>, String> {
    if STUB.is_empty() {
        return Err("`koli build` exists only for Windows and Linux x86-64".into());
    }
    let object = match llvm {
        Some(engine) => engine.emit(program, emit)?,
        None => crate::codegen::emit(program)?,
    };
    if cfg!(windows) {
        crate::pe::link(STUB, &object, file, src)
    } else {
        crate::elfexe::link(STUB, &object, file, src)
    }
}

/// Impronta di un eseguibile. Due processi che compilano lo stesso programma devono
/// dare la stessa: un indirizzo di processo rimasto nel codice la cambierebbe.
pub fn digest(bytes: &[u8]) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    bytes.hash(&mut hasher);
    hasher.finish()
}

/// Scrive accanto alla destinazione e poi rinomina: in caso di errore la
/// destinazione resta com'era.
pub fn write(out: &str, bytes: &[u8]) -> Result<(), String> {
    let path = Path::new(out);
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(format!(".{}.tmp", std::process::id()));
    let temp = path.with_file_name(name);
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    // Il file nasce eseguibile, nei limiti della `umask`.
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o777);
    let written = options.open(&temp).and_then(|mut f| f.write_all(bytes));
    if let Err(e) = written {
        // Un file trovato già lì non è nostro e non si tocca.
        if e.kind() != ErrorKind::AlreadyExists {
            let _ = std::fs::remove_file(&temp);
        }
        return Err(format!("{out}: cannot write ({e})"));
    }
    // L'antivirus può tenere aperto per un istante un file appena scritto.
    let mut result = std::fs::rename(&temp, path);
    for _ in 0..20 {
        match &result {
            Err(e) if e.kind() == ErrorKind::PermissionDenied => {
                std::thread::sleep(Duration::from_millis(50));
                result = std::fs::rename(&temp, path);
            }
            _ => break,
        }
    }
    result.map_err(|e| {
        let _ = std::fs::remove_file(&temp);
        if e.kind() == ErrorKind::PermissionDenied {
            format!("{out}: the file is in use or read-only, it was not changed")
        } else {
            format!("{out}: cannot write ({e})")
        }
    })
}
