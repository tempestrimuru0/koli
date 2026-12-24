//! `extern`: la crate di prova in `tests/ffi/probe`, sui due motori e negli
//! eseguibili.
//! Serve `cargo`; la rete no, `koli-ffi` si usa per percorso.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::OnceLock;

fn koli(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_koli"))
        .args(args)
        .output()
        .expect("koli")
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).replace("\r\n", "\n")
}

fn str_of(path: &Path) -> &str {
    path.to_str().expect("percorso UTF-8")
}

/// Una copia di `tests/ffi`, così `target/` non finisce fra i sorgenti.
fn fixture() -> &'static Path {
    static DIR: OnceLock<PathBuf> = OnceLock::new();
    DIR.get_or_init(|| {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("ffi");
        std::fs::create_dir_all(dir.join("probe/src")).expect("cartella");
        for file in ["types.koli", "helper.koli", "probe/src/lib.rs"] {
            std::fs::copy(root.join("tests/ffi").join(file), dir.join(file)).expect("copia");
        }
        let manifest =
            std::fs::read_to_string(root.join("tests/ffi/probe/Cargo.toml")).expect("Cargo.toml");
        let ffi = root
            .join("rust/koli-ffi")
            .to_string_lossy()
            .replace('\\', "/");
        std::fs::write(
            dir.join("probe/Cargo.toml"),
            manifest.replace("../../../rust/koli-ffi", &ffi),
        )
        .expect("Cargo.toml");
        dir
    })
}

fn engines() -> Vec<&'static [&'static str]> {
    let probe = fixture().join("sonda.koli");
    std::fs::write(&probe, "fn main() {\n}\n").expect("sonda");
    let mut engines: Vec<&[&str]> = vec![&["run"]];
    if koli(&["run", "--llvm", str_of(&probe)]).status.success() {
        engines.push(&["run", "--llvm"]);
    }
    engines
}

fn expected() -> String {
    let out = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/ffi/types.out");
    std::fs::read_to_string(out)
        .expect("uscita attesa")
        .replace("\r\n", "\n")
}

#[test]
fn every_type_on_both_engines() {
    let program = fixture().join("types.koli");
    for engine in engines() {
        for extra in [&[][..], &["--check-memory"], &["--no-opt"]] {
            let args: Vec<&str> = [engine, extra, &["--stats", str_of(&program)]].concat();
            let o = koli(&args);
            let err = text(&o.stderr);
            assert!(o.status.success(), "{args:?}: {err}");
            assert_eq!(text(&o.stdout), expected(), "{args:?}: {err}");
            // Tutto ciò che la libreria ha dato è stato liberato.
            assert!(err.contains(" live=0 "), "{args:?}: {err}");
        }
    }
}

/// Lancia `exe` da una cartella vuota, con un `PATH` che non porta alla libreria.
fn bare(exe: &Path) -> Output {
    let empty = fixture().join("vuota");
    std::fs::create_dir_all(&empty).expect("cartella");
    let mut command = Command::new(exe);
    command.current_dir(empty).env_clear();
    if cfg!(windows) {
        let root = std::env::var("SystemRoot").expect("SystemRoot");
        command
            .env("PATH", format!("{root}\\System32;{root}"))
            .env("SystemRoot", &root);
    }
    command.output().expect("eseguibile")
}

#[test]
fn executables_load_the_library_next_to_them() {
    let program = fixture().join("types.koli");
    for (name, fast) in [("veloce", true), ("llvm", false)] {
        let out = fixture().join(name);
        std::fs::create_dir_all(&out).expect("cartella");
        let suffix = std::env::consts::EXE_SUFFIX;
        let exe = out.join(format!("types{suffix}"));
        let mut args = vec!["build", str_of(&program), "-o", str_of(&exe)];
        if fast {
            args.push("--fast");
        }
        // Due volte: la copia sopra quella di prima deve riuscire.
        for _ in 0..2 {
            let o = koli(&args);
            assert!(o.status.success(), "{}", text(&o.stderr));
        }
        let library = if cfg!(windows) {
            "probe.dll"
        } else {
            "libprobe.so"
        };
        let dll = out.join(library);
        assert!(dll.is_file());
        // Un file di altri con lo stesso nome non si copre.
        let ours = std::fs::read(&dll).expect("libreria");
        std::fs::write(&dll, "di altri").expect("scrittura");
        let o = koli(&args);
        assert_eq!(o.status.code(), Some(2), "{}", text(&o.stderr));
        assert_eq!(std::fs::read(&dll).expect("libreria"), b"di altri");
        std::fs::write(&dll, ours).expect("scrittura");
        let o = bare(&exe);
        assert!(o.status.success(), "{}", text(&o.stderr));
        assert_eq!(text(&o.stdout), expected());
        // Programma e libreria spostati insieme in un'altra cartella.
        let moved = fixture().join(format!("{name} spostato"));
        let _ = std::fs::remove_dir_all(&moved);
        std::fs::rename(&out, &moved).expect("spostamento");
        let o = bare(&moved.join(format!("types{suffix}")));
        assert!(o.status.success(), "{}", text(&o.stderr));
        assert_eq!(text(&o.stdout), expected());
        std::fs::rename(&moved, &out).expect("spostamento");
        std::fs::remove_file(&dll).expect("libreria");
        let o = bare(&exe);
        let err = text(&o.stderr);
        assert_eq!(o.status.code(), Some(101), "{err}");
        assert!(
            err.starts_with("trap[T09] ") && err.contains("cannot load library `probe`"),
            "{err}"
        );
    }
}

/// Ogni dichiarazione sbagliata e ogni guasto danno un messaggio con la posizione.
#[test]
fn wrong_declarations_and_failures_stop_with_a_message() {
    let cases = [
        (
            "tipo",
            "fn add(a: str, b: i64) -> i64",
            "print(add(\"1\", 2))",
            "`probe.add`: argument 1: the declaration says str, the function takes i64",
        ),
        (
            "numero",
            "fn add(a: i64) -> i64",
            "print(add(1))",
            "`probe.add`: the declaration has 1 parameters, the function takes 2",
        ),
        (
            "ritorno",
            "fn add(a: i64, b: i64) -> str",
            "print(add(1, 2))",
            "`probe.add` returned i64, the declaration says str",
        ),
        (
            "simbolo",
            "fn absent() -> i64",
            "print(absent())",
            "library `probe` has no function `absent` (symbol `koli1_absent`)",
        ),
        (
            "panico",
            "fn boom(s: str) -> i64",
            "print(boom(\"now\"))",
            "`probe.boom`: panicked: boom: now",
        ),
        (
            "non_utf8",
            "fn not_utf8(n: i64) -> str\n    fn shout(s: str) -> str",
            "print(shout(not_utf8(20)))",
            "`probe.shout`: argument 1: the text is not valid UTF-8",
        ),
        (
            "senza_valore",
            "fn maybe(n: i64) -> i64",
            "print(maybe(0))",
            "`probe.maybe` returned none, the declaration says i64",
        ),
    ];
    for engine in engines() {
        for (name, declaration, call, message) in cases {
            let file = fixture().join(format!("{name}.koli"));
            let program = format!(
                "extern \"probe\" {{\n    {declaration}\n}}\n\nfn main() {{\n    print(\"start\")\n    {call}\n}}\n"
            );
            std::fs::write(&file, program).expect("programma");
            let args: Vec<&str> = [engine, &[str_of(&file)]].concat();
            let o = koli(&args);
            let err = text(&o.stderr);
            assert_eq!(o.status.code(), Some(101), "{name}: {err}");
            assert_eq!(text(&o.stdout), "start\n", "{name}");
            assert!(
                err.contains("trap[T09] ") && err.contains(message),
                "{name}: {err}"
            );
        }
    }
}

#[test]
fn only_called_libraries_are_needed() {
    let file = fixture().join("assente.koli");
    let declared = "extern \"ghost\" {\n    fn f() -> i64\n}\n\nfn main() {\n";
    std::fs::write(&file, format!("{declared}    print(1)\n}}\n")).expect("programma");
    let o = koli(&["run", str_of(&file)]);
    assert!(o.status.success(), "{}", text(&o.stderr));
    std::fs::write(&file, format!("{declared}    print(f())\n}}\n")).expect("programma");
    // `check` non costruisce né carica niente.
    assert!(koli(&["check", str_of(&file)]).status.success());
    let o = koli(&["run", str_of(&file)]);
    let err = text(&o.stderr);
    assert_eq!(o.status.code(), Some(101), "{err}");
    assert!(err.contains("cannot load library `ghost`"), "{err}");
}

/// `cargo` cerca `.cargo/config.toml` e `rust-toolchain.toml` dalla cartella in cui
/// parte, e quei file scelgono quali programmi eseguire: parte da quella della
/// crate, non da quella di chi lancia koli.
#[test]
fn cargo_ignores_the_configuration_of_the_current_folder() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("cargo_cwd");
    let krate = dir.join("proj/words");
    let elsewhere = dir.join("elsewhere");
    std::fs::create_dir_all(krate.join("src")).expect("cartella");
    std::fs::create_dir_all(elsewhere.join(".cargo")).expect("cartella");
    let write = |path: PathBuf, text: &str| std::fs::write(path, text).expect("scrittura");
    write(
        krate.join("Cargo.toml"),
        "[package]\nname = \"words\"\nversion = \"0.0.0\"\nedition = \"2021\"\n\
         [lib]\ncrate-type = [\"cdylib\"]\n[workspace]\n",
    );
    write(krate.join("src/lib.rs"), "");
    write(
        dir.join("proj/main.koli"),
        "extern \"words\" {\n    fn f() -> i64\n}\nfn main() {\n    if len(\"\") == 1 { print(f()) }\n}\n",
    );
    write(
        elsewhere.join(".cargo/config.toml"),
        "[build]\nrustc-wrapper = \"planted-program\"\n",
    );
    let o = Command::new(env!("CARGO_BIN_EXE_koli"))
        .args(["run", "../proj/main.koli"])
        .current_dir(&elsewhere)
        .output()
        .expect("koli");
    let err = text(&o.stderr);
    assert!(o.status.success(), "{err}");
}

/// Senza `.exe` il programma può chiamarsi come la libreria da copiargli accanto:
/// la copia lo sovrascriverebbe.
#[cfg(unix)]
#[test]
fn a_program_cannot_take_the_name_of_its_library() {
    let out = fixture().join("omonimo");
    std::fs::create_dir_all(&out).expect("cartella");
    let program = fixture().join("types.koli");
    let exe = out.join("libprobe.so");
    let o = koli(&["build", "--fast", str_of(&program), "-o", str_of(&exe)]);
    let err = text(&o.stderr);
    assert_eq!(o.status.code(), Some(2), "{err}");
    assert!(err.contains("is the name of the library `probe`"), "{err}");
    assert!(!exe.exists());
}
