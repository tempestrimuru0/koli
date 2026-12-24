//! Le librerie dinamiche di `extern`: dove stanno, `cargo build` per quelle che
//! sono crate Rust, e la copia accanto all'eseguibile.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::aot;
use crate::foreign::file_name;

/// Il file di ogni libreria, costruita se è una crate. `libraries` sono coppie
/// (nome, cartella del file che la dichiara). Una libreria che non c'è non è un
/// errore qui: lo dice la prima chiamata.
pub fn prepare(libraries: &[(String, String)]) -> Result<Vec<(String, PathBuf)>, String> {
    libraries
        .iter()
        .map(|(name, dir)| {
            let dir = Path::new(if dir.is_empty() { "." } else { dir });
            Ok((name.clone(), locate(name, dir)?))
        })
        .collect()
}

fn locate(name: &str, dir: &Path) -> Result<PathBuf, String> {
    // Assoluto: `cargo` parte da questa cartella, non da quella di chi lancia koli.
    let folder = std::path::absolute(dir.join(name)).map_err(|e| format!("{name}: {e}"))?;
    let manifest = folder.join("Cargo.toml");
    if !manifest.is_file() {
        return Ok(dir.join(file_name(name)));
    }
    let target = folder.join("target");
    let built = target
        .join("release")
        .join(file_name(&name.replace('-', "_")));
    let status = Command::new("cargo")
        .args(["build", "--release", "--quiet", "--manifest-path"])
        .arg(&manifest)
        .arg("--target-dir")
        .arg(&target)
        // Da qui `cargo` legge `.cargo/config.toml` e `rust-toolchain.toml`, che
        // scelgono quali programmi eseguire.
        .current_dir(&folder)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .status();
    match status {
        Ok(s) if s.success() => Ok(built),
        Ok(_) => Err(format!("`cargo build` failed for library `{name}`")),
        // Senza cargo vale la libreria già costruita.
        Err(_) if built.is_file() => Ok(built),
        Err(e) => Err(format!("cannot run `cargo` to build library `{name}`: {e}")),
    }
}

/// Errore se `copy` coprirebbe un file che non è una libreria per koli.
pub fn check_copy(libraries: &[(String, PathBuf)], exe: &str) -> Result<(), String> {
    let dir = Path::new(exe).parent().unwrap_or(Path::new(""));
    for (name, _) in libraries {
        let to = dir.join(file_name(name));
        // Senza `.exe`, il programma può chiamarsi come la libreria da copiargli
        // accanto: la copia lo sovrascriverebbe.
        if to.file_name() == Path::new(exe).file_name() {
            return Err(format!(
                "{exe}: is the name of the library `{name}`: choose another name for the program"
            ));
        }
        // Ogni funzione per koli è esportata con questo prefisso.
        let foreign =
            to.exists() && !std::fs::read(&to).is_ok_and(|b| b.windows(6).any(|w| w == b"koli1_"));
        if foreign {
            return Err(format!(
                "{}: already exists and is not a koli library: choose another folder for the program",
                to.display()
            ));
        }
    }
    Ok(())
}

/// Copia ogni libreria accanto a `exe`, con il nome che l'eseguibile cerca.
pub fn copy(libraries: &[(String, PathBuf)], exe: &str) -> Result<(), String> {
    let dir = Path::new(exe).parent().unwrap_or(Path::new(""));
    for (name, from) in libraries {
        let to = dir.join(file_name(name));
        let same = std::fs::canonicalize(&to)
            .ok()
            .zip(std::fs::canonicalize(from).ok())
            .is_some_and(|(a, b)| a == b);
        if same {
            continue;
        }
        let bytes = std::fs::read(from)
            .map_err(|e| format!("library `{name}`: cannot read {}: {e}", from.display()))?;
        aot::write(&to.to_string_lossy(), &bytes)?;
    }
    Ok(())
}
