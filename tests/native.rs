//! `extern "koli"`: ogni funzione nativa sui due motori e in `.exe`. Le librerie
//! incluse le avvolgono; qui si dichiarano direttamente, con `KOLI_TEST_NATIVE`.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

const INPUT: &str = "alpha\r\n\na longer line, more than fifteen bytes";

fn native(mut command: Command, dir: &Path) -> Output {
    let mut child = command
        .current_dir(dir)
        .env("KOLI_TEST_NATIVE", "1")
        .env("KOLI_NATIVE_VALUE", "value")
        .env_remove("KOLI_NATIVE_ABSENT")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("avvio");
    let _ = child
        .stdin
        .take()
        .expect("stdin")
        .write_all(INPUT.as_bytes());
    child.wait_with_output().expect("attesa")
}

fn koli() -> Command {
    Command::new(env!("CARGO_BIN_EXE_koli"))
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).replace("\r\n", "\n")
}

fn source(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/native")
        .join(name)
}

fn expected(name: &str) -> String {
    std::fs::read_to_string(source(name))
        .expect("uscita attesa")
        .replace("\r\n", "\n")
}

/// Cartella nuova e vuota.
fn fresh(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("native")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("cartella");
    dir
}

/// Come si esegue un programma: un motore di `run`, o un eseguibile.
fn ways(program: &Path, name: &str) -> Vec<(String, Command)> {
    let args = ["one", "two words"];
    let mut ways = Vec::new();
    let llvm = koli()
        .args(["run", "--llvm"])
        .arg(source("math.koli"))
        .env("KOLI_TEST_NATIVE", "1")
        .output()
        .expect("koli")
        .status
        .success();
    for engine in [&["run"][..], &["run", "--llvm"]] {
        if engine.len() > 1 && !llvm {
            continue;
        }
        let mut run = koli();
        run.args(engine).arg(program).arg("--").args(args);
        ways.push((engine.join(" "), run));
    }
    if cfg!(windows) {
        for (kind, extra) in [("exe", &[][..]), ("exe --fast", &["--fast"])] {
            let dir = fresh(&format!("build {name} {kind}"));
            let exe = dir.join("p.exe");
            let o = koli()
                .arg("build")
                .args(extra)
                .arg(program)
                .arg("-o")
                .arg(&exe)
                .env("KOLI_TEST_NATIVE", "1")
                .output()
                .expect("koli");
            assert!(o.status.success(), "{}", text(&o.stderr));
            let mut run = Command::new(exe);
            run.args(args);
            ways.push((kind.to_string(), run));
        }
    }
    ways
}

#[test]
fn system_functions() {
    for (i, (way, command)) in ways(&source("system.koli"), "system")
        .into_iter()
        .enumerate()
    {
        let o = native(command, &fresh(&format!("system {i}")));
        let err = text(&o.stderr);
        assert_eq!(o.status.code(), Some(3), "{way}: {err}");
        assert_eq!(text(&o.stdout), expected("system.out"), "{way}: {err}");
        assert!(err.ends_with("to stderr\n"), "{way}: {err}");
    }
}

#[test]
fn math_functions() {
    for (way, command) in ways(&source("math.koli"), "math") {
        let o = native(command, &fresh("math"));
        assert!(o.status.success(), "{way}: {}", text(&o.stderr));
        assert_eq!(text(&o.stdout), expected("math.out"), "{way}");
    }
}

#[test]
fn a_wrong_native_declaration_does_not_compile() {
    let dir = fresh("sbagliate");
    for (declaration, message) in [
        (
            "fn sin(x: i64) -> f64",
            "wrong declaration of the native function `sin`",
        ),
        (
            "fn read_file(path: str) -> str",
            "wrong declaration of the native function `read_file`",
        ),
        ("fn absent()", "koli has no native function `absent`"),
    ] {
        let file = dir.join("a.koli");
        let program = format!("extern \"koli\" {{\n    {declaration}\n}}\n\nfn main() {{\n}}\n");
        std::fs::write(&file, program).expect("programma");
        let mut check = koli();
        check.arg("check").arg(&file);
        let o = native(check, &dir);
        let err = text(&o.stderr);
        assert_eq!(o.status.code(), Some(1), "{err}");
        assert!(
            err.contains("error[E0903]") && err.contains(message),
            "{err}"
        );
    }
}
