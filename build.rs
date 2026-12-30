//! Compila il programma base di `koli build` (`src/stub.rs`) con il solo `rustc`:
//! usa la libreria standard e gli stessi file del runtime di koli. `koli` ne
//! incorpora i byte, così chi compila un programma koli non ha bisogno d'altro.

use std::path::PathBuf;
use std::process::Command;

fn main() {
    let sources = [
        "stub", "shared", "runtime", "strings", "heap", "builtins", "par", "diag", "foreign",
        "native", "pages", "float", "hardware", "sort",
    ];
    for name in sources {
        println!("cargo:rerun-if-changed=src/{name}.rs");
    }
    let var = |name: &str| std::env::var(name).unwrap_or_default();
    // `koli.exe` non deve chiedere `vcruntime140.dll`, che non è in ogni Windows:
    // la parte di Visual C++ va dentro, quella di Windows (UCRT) resta sua. Si fa
    // qui e non in `.cargo/config.toml`, che varrebbe anche per i progetti nelle
    // sottocartelle; queste opzioni valgono solo per gli eseguibili di koli.
    if var("CARGO_CFG_TARGET_ENV") == "msvc" {
        for lib in [
            "msvcrt",
            "msvcrtd",
            "vcruntime",
            "vcruntimed",
            "libcmtd",
            "libvcruntimed",
            "libucrt",
            "libucrtd",
        ] {
            println!("cargo:rustc-link-arg-bins=/NODEFAULTLIB:{lib}.lib");
        }
        for lib in ["libcmt", "libvcruntime", "ucrt"] {
            println!("cargo:rustc-link-arg-bins=/DEFAULTLIB:{lib}.lib");
        }
    }
    libraries(&PathBuf::from(var("OUT_DIR")).join("libs.rs"));
    let out = PathBuf::from(var("OUT_DIR")).join("stub.exe");
    // Altrove non c'è un programma base: `koli build` lo dice.
    let os = var("CARGO_CFG_TARGET_OS");
    let linux = os == "linux" && var("CARGO_CFG_TARGET_ENV") == "gnu";
    if !(os == "windows" || linux) || var("CARGO_CFG_TARGET_ARCH") != "x86_64" {
        std::fs::write(out, []).expect("scrittura del programma base vuoto");
        return;
    }
    let mut rustc = Command::new(var("RUSTC"));
    rustc.args([
        "--edition=2021",
        "--crate-name=koli_stub",
        "--crate-type=bin",
        "--target",
        &var("TARGET"),
        "-Copt-level=3",
        "-Ccodegen-units=1",
        "-Clto=fat",
        "-Cstrip=symbols",
    ]);
    if linux {
        // Dinamico verso la glibc: `extern` usa `dlopen`, che in un eseguibile
        // statico non è affidabile. Il resto va dentro: al posto di `libgcc_s.so`
        // il linker trova questo copione, che prende le versioni statiche.
        let dir = PathBuf::from(var("OUT_DIR")).join("gcc");
        std::fs::create_dir_all(&dir).expect("cartella per libgcc");
        std::fs::write(dir.join("libgcc_s.so"), "GROUP ( -lgcc_eh -lgcc )\n")
            .expect("copione per libgcc");
        rustc.arg(format!("-Lnative={}", dir.display()));
    } else {
        // La libreria C dentro l'eseguibile: niente `vcruntime140.dll`, che non
        // è in ogni Windows.
        rustc.arg("-Ctarget-feature=+crt-static");
    }
    if let Ok(linker) = std::env::var("RUSTC_LINKER") {
        rustc.arg(format!("-Clinker={linker}"));
    }
    let status = rustc
        .arg("src/stub.rs")
        .arg("-o")
        .arg(&out)
        .status()
        .expect("avvio di rustc");
    assert!(
        status.success(),
        "il programma base di `koli build` non compila"
    );
}

/// L'elenco delle librerie incluse, da ogni `lib/NOME.koli`: aggiungerne una non
/// chiede altro codice.
fn libraries(out: &std::path::Path) {
    println!("cargo:rerun-if-changed=lib");
    let mut names: Vec<String> = std::fs::read_dir("lib")
        .into_iter()
        .flatten()
        .filter_map(|entry| {
            let name = entry.expect("voce di lib").file_name();
            Some(name.to_str()?.strip_suffix(".koli")?.to_string())
        })
        .collect();
    names.sort();
    let mut list = "pub const LIBS: &[(&str, &str)] = &[\n".to_string();
    for name in names {
        list += &format!(
            "    ({name:?}, include_str!(concat!(env!(\"CARGO_MANIFEST_DIR\"), \"/lib/{name}.koli\"))),\n"
        );
    }
    std::fs::write(out, list + "];\n").expect("elenco delle librerie");
}
