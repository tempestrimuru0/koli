//! `koli build`: ogni eseguibile si comporta come `koli run` sullo stesso file.
//!
//! Nella suite gli eseguibili si compilano con `--fast` (Cranelift): LLVM sui
//! programmi enormi impiega decine di secondi. Di LLVM entra un campione, se c'è.
//! Nella suite entrano le prove brevi. Il confronto completo (tutti i programmi,
//! quelli di `bench/` e molti casuali) è a parte, perché dura minuti:
//! `cargo test --release --test exe -- --ignored`.

// Il generatore è condiviso con `run.rs`: qui non serve tutto.
#[allow(dead_code)]
mod random;

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// L'estensione degli eseguibili: nessuna su Linux.
const EXE: &str = if cfg!(windows) { "exe" } else { "" };
const DEADLINE: Duration = Duration::from_secs(240);
/// Pochi insieme: il PC è in uso e l'antivirus analizza ogni eseguibile nuovo.
const WORKERS: usize = 2;

fn deadline(mut command: Command, input: &[u8], what: &str) -> Output {
    fn drain(mut pipe: impl Read + Send + 'static) -> std::thread::JoinHandle<Vec<u8>> {
        std::thread::spawn(move || {
            let mut bytes = Vec::new();
            pipe.read_to_end(&mut bytes).expect("lettura dell'output");
            bytes
        })
    }
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap_or_else(|e| panic!("{what}: {e}"));
    let mut pipe = child.stdin.take().expect("stdin");
    let bytes = input.to_vec();
    // Il programma può non leggere: un errore di scrittura non interessa.
    let writer = std::thread::spawn(move || {
        let _ = pipe.write_all(&bytes);
    });
    let stdout = drain(child.stdout.take().expect("stdout"));
    let stderr = drain(child.stderr.take().expect("stderr"));
    let start = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().expect("attesa") {
            break status;
        }
        if start.elapsed() > DEADLINE {
            let _ = child.kill();
            panic!("{what}: non termina entro {DEADLINE:?}");
        }
        std::thread::sleep(Duration::from_millis(2));
    };
    writer.join().expect("stdin");
    Output {
        status,
        stdout: stdout.join().expect("stdout"),
        stderr: stderr.join().expect("stderr"),
    }
}

/// Il messaggio di Rust per lo stack esaurito contiene il numero del thread,
/// diverso a ogni esecuzione.
fn without_thread_id(err: &[u8]) -> Vec<u8> {
    let mut out = err.to_vec();
    if text(err).contains("has overflowed its stack") {
        out.retain(|b| !b.is_ascii_digit());
    }
    out
}

fn koli(args: &[&str]) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_koli"));
    command.args(args);
    deadline(command, b"", &format!("koli {args:?}"))
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

fn str_of(path: &Path) -> &str {
    path.to_str().expect("percorso UTF-8")
}

/// Cartella nuova, con spazi e lettere accentate nel nome.
fn fresh(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("koli build è qui {}", std::process::id()))
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("cartella di prova");
    dir
}

/// A prova riuscita le cartelle si tolgono; se fallisce restano da guardare.
fn clean(dirs: &[&Path]) {
    for dir in dirs {
        let _ = std::fs::remove_dir_all(dir);
        // La cartella comune se ne va con l'ultima.
        if let Some(parent) = dir.parent() {
            let _ = std::fs::remove_dir(parent);
        }
    }
}

/// L'eseguibile da una cartella vuota e con un ambiente nudo: resta il solo
/// necessario al sistema.
fn bare(exe: &Path, empty: &Path) -> Command {
    let mut command = Command::new(exe);
    command.current_dir(empty).env_clear();
    if cfg!(windows) {
        let root = std::env::var("SystemRoot").expect("SystemRoot");
        command
            .env("PATH", format!("{root}\\System32;{root}"))
            .env("SystemRoot", &root);
    } else {
        command.env("PATH", "/usr/bin:/bin");
    }
    command
}

/// Con quale generatore compilare un eseguibile.
#[derive(Clone, Copy, PartialEq)]
enum Engine {
    Fast,
    Llvm,
}

impl Engine {
    fn build_args(self) -> &'static [&'static str] {
        match self {
            Engine::Fast => &["build", "--fast"],
            Engine::Llvm => &["build"],
        }
    }

    /// Ciò che `build` scrive su stderr quando riesce.
    fn note(self) -> &'static str {
        match self {
            Engine::Fast => "koli: code generated with Cranelift (--fast)",
            Engine::Llvm => "koli: code generated with LLVM",
        }
    }
}

/// Vero se `koli build` trova LLVM.
fn llvm_available() -> bool {
    // Una volta sola: più prove insieme si contenderebbero la cartella della sonda.
    static FOUND: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *FOUND.get_or_init(|| {
        let dir = fresh("sonda");
        let file = source(&dir, "sonda.koli", "fn main() {\n}\n");
        let exe = dir.join("sonda").with_extension(EXE);
        let o = koli(&["build", str_of(&file), "-o", str_of(&exe)]);
        let found = text(&o.stderr).trim_end() == Engine::Llvm.note();
        clean(&[&dir]);
        found
    })
}

fn build(source: &Path, exe: &Path, engine: Engine) {
    let mut args = engine.build_args().to_vec();
    args.extend([str_of(source), "-o", str_of(exe)]);
    let o = koli(&args);
    assert!(
        o.status.success() && o.stdout.is_empty() && text(&o.stderr).trim_end() == engine.note(),
        "build di {}: {} {}",
        source.display(),
        o.status,
        text(&o.stderr)
    );
}

/// Compila ed esegue in entrambi i modi con lo stesso input.
fn same(
    source: &Path,
    exe: &Path,
    empty: &Path,
    input: &[u8],
    engine: Engine,
) -> Result<Output, String> {
    build(source, exe, engine);
    let mut run = Command::new(env!("CARGO_BIN_EXE_koli"));
    run.args(["run", str_of(source)]);
    let want = deadline(run, input, &format!("run {}", source.display()));
    let got = deadline(
        bare(exe, empty),
        input,
        &format!("exe {}", source.display()),
    );
    if got.status != want.status
        || got.stdout != want.stdout
        || without_thread_id(&got.stderr) != without_thread_id(&want.stderr)
    {
        return Err(format!(
            "run: {} {:?} {:?}\nexe: {} {:?} {:?}",
            want.status,
            text(&want.stdout),
            text(&want.stderr),
            got.status,
            text(&got.stdout),
            text(&got.stderr),
        ));
    }
    Ok(got)
}

/// Un file per thread libero; `test` riceve anche il numero del thread.
fn parallel(files: &[PathBuf], test: impl Fn(usize, &Path) -> Result<(), String> + Sync) {
    let next = AtomicUsize::new(0);
    let failures = Mutex::new(Vec::new());
    std::thread::scope(|s| {
        for worker in 0..WORKERS {
            let (next, failures, test) = (&next, &failures, &test);
            s.spawn(move || {
                while let Some(f) = files.get(next.fetch_add(1, Ordering::Relaxed)) {
                    if let Err(e) = test(worker, f) {
                        let line = format!("{}: {e}", f.display());
                        failures.lock().expect("lock").push(line);
                    }
                }
            });
        }
    });
    let failures = failures.into_inner().expect("lock");
    assert!(
        failures.is_empty(),
        "{} su {} falliti:\n{}",
        failures.len(),
        files.len(),
        failures.join("\n")
    );
}

/// I programmi di una cartella, relativa alla radice del progetto.
fn files(dir: &str) -> Vec<PathBuf> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join(dir);
    let mut out: Vec<PathBuf> = std::fs::read_dir(dir)
        .expect("cartella dei programmi")
        .map(|e| e.expect("voce").path())
        .filter(|p| p.extension().is_some_and(|x| x == "koli"))
        .collect();
    out.sort();
    assert!(!out.is_empty(), "nessun programma");
    out
}

/// Due processi compilano tutti i programmi di `tests/` e ne confrontano le
/// impronte. Un indirizzo di processo finito nel codice o nei dati cambia da un
/// processo all'altro: qui si vede, senza eseguire né scrivere niente. E ogni
/// programma passa dal collegatore.
#[test]
fn every_program_builds_the_same_twice() {
    let mut programs = files("tests/ok");
    programs.extend(files("tests/trap"));
    same_twice("impronte", &programs, Engine::Fast);
    if llvm_available() {
        same_twice("impronte llvm", &sample(), Engine::Llvm);
    }
}

fn same_twice(name: &str, programs: &[PathBuf], engine: Engine) {
    let dir = fresh(name);
    let list: Vec<&str> = programs.iter().map(|p| str_of(p)).collect();
    let list = source(&dir, "elenco.txt", &list.join("\n"));
    let once = || {
        let mut args = engine.build_args().to_vec();
        args.extend(["--digest", str_of(&list)]);
        let o = koli(&args);
        assert!(o.status.success(), "{}", text(&o.stderr));
        text(&o.stdout)
    };
    let (first, second) = std::thread::scope(|s| {
        let other = s.spawn(once);
        (once(), other.join().expect("secondo processo"))
    });
    assert_eq!(first.lines().count(), programs.len());
    let different: Vec<&str> = first
        .lines()
        .zip(second.lines())
        .filter(|(a, b)| a != b)
        .map(|(a, _)| a)
        .collect();
    assert!(different.is_empty(), "eseguibili diversi:\n{different:#?}");
    clean(&[&dir]);
}

/// Compila ed esegue in entrambi i modi i programmi dati.
fn same_all(name: &str, programs: &[PathBuf], engine: Engine) {
    let (out, empty) = (fresh(name), fresh(&format!("vuota {name}")));
    parallel(programs, |_, f| {
        let exe = out.join(f.file_stem().expect("nome")).with_extension(EXE);
        same(f, &exe, &empty, b"", engine).map(|_| ())
    });
    clean(&[&out, &empty]);
}

/// Uno per famiglia: letterali, stringhe, array annidati (la tabella dei tipi),
/// struct, `f64`, testo, `par for` e trap, anche con un blocco che non termina.
fn sample() -> Vec<PathBuf> {
    [
        "ok/literals",
        "ok/print_many",
        "ok/split",
        "ok/nested_tree",
        "ok/nested_par",
        "ok/m7b_enum",
        "ok/m7b_exits",
        "ok/str_par",
        "ok/m7_math",
        "trap/par_endless",
        "trap/m7_row_bounds",
    ]
    .iter()
    .map(|name| Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("tests/{name}.koli")))
    .collect()
}

#[test]
fn a_few_of_each_kind() {
    same_all("famiglie", &sample(), Engine::Fast);
    if llvm_available() {
        same_all("famiglie llvm", &sample(), Engine::Llvm);
    }
}

/// Programmi su più file e librerie incluse.
#[test]
fn modules_and_libraries() {
    let mut programs = files("tests/modules");
    if Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/lib")
        .is_dir()
    {
        programs.extend(files("tests/lib"));
    }
    same_all("moduli", &programs, Engine::Fast);
    if llvm_available() {
        same_all("moduli llvm", &programs, Engine::Llvm);
    }
}

/// Tutto: dura minuti.
#[test]
#[ignore = "dura minuti: si lancia con -- --ignored"]
fn everything() {
    assert!(llvm_available(), "il confronto completo vuole LLVM");
    for engine in [Engine::Fast, Engine::Llvm] {
        all_of(engine);
    }
}

fn all_of(engine: Engine) {
    for (name, dir) in [
        ("ok", "tests/ok"),
        ("trap", "tests/trap"),
        ("bench", "bench/koli"),
        ("difficili", "bench/difficili/koli"),
        ("m7", "bench/ai/m7/koli"),
    ] {
        same_all(name, &files(dir), engine);
    }
    // Lo stack esaurito: stesso codice di sistema e stesso messaggio.
    let (dir, empty) = (fresh("profondo"), fresh("vuota profondo"));
    let deep = "fn down(n: i64) -> i64 {\n    let a = array(4, n)\n    if n == 0 {\n        \
        return a[0]\n    }\n    return down(n - 1) + a[1]\n}\nfn main() {\n    \
        print(down(100000000))\n}\n";
    let file = source(&dir, "ricorsione.koli", deep);
    let exe = dir.join("ricorsione").with_extension(EXE);
    same(&file, &exe, &empty, b"", engine).expect("ricorsione");
    clean(&[&dir, &empty]);

    // La corsa tra thread è rara: i trap in `par for` si ripetono.
    for _ in 0..5 {
        let traps: Vec<PathBuf> = files("tests/trap")
            .into_iter()
            .filter(|f| {
                f.file_name()
                    .is_some_and(|n| n.to_string_lossy().starts_with("par_"))
            })
            .collect();
        same_all("ripetuti", &traps, engine);
    }
    let count: u64 = std::env::var("KOLI_EXE_RANDOM")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(300);
    let dir = fresh("casuali");
    let sources: Vec<PathBuf> = (0..count)
        .map(|seed| source(&dir, &format!("r{seed}.koli"), &random::program(seed)))
        .collect();
    same_all("casuali eseguiti", &sources, engine);
    clean(&[&dir]);
}

fn source(dir: &Path, name: &str, src: &str) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, src).expect("sorgente di prova");
    path
}

/// Ciò che nei test di `run` non è un file di `tests/`.
#[test]
fn special_programs() {
    special(Engine::Fast);
    if llvm_available() {
        special(Engine::Llvm);
    }
}

fn special(engine: Engine) {
    let (dir, empty) = (fresh("speciali"), fresh("vuota speciali"));
    let check = |name: &str, src: &str, input: &[u8]| {
        let file = source(&dir, name, src);
        same(&file, &file.with_extension(EXE), &empty, input, engine).unwrap_or_else(|e| {
            panic!("{name}: {e}");
        })
    };

    let read = "fn main() {\n    let a = read_input()\n    let b = read_input()\n    \
                print(len(a))\n    print(len(b))\n    print(a)\n}\n";
    let input = b"riga uno\r\nriga \xff\x00 due\n";
    let got = check("input.koli", read, input);
    assert!(got.stdout.ends_with(b"due\n\n"), "{:?}", text(&got.stdout));
    check("input vuoto.koli", read, b"");

    // Letterali oltre 7 byte: in una funzione integrata e in un corpo di `par for`.
    let literals = "fn tag() -> str {\n    return \"un letterale lungo è\"\n}\n\
        fn main() {\n    var v = array(64, \"\")\n    par for i in 0..64, part in mut v by 1 {\n        \
        part[0] = tag() + \" e un altro letterale\"\n    }\n    for s in v {\n        \
        print(s + tag())\n    }\n    print(\"abcdefgh\" == \"abcdefgh\")\n}\n";
    let got = check("letterali.koli", literals, b"");
    assert_eq!(got.status.code(), Some(0), "{}", text(&got.stderr));

    // Molti rami sullo stesso intero: LLVM ne fa tabelle di salto, che stanno nei
    // dati e si riferiscono al codice.
    let arms: String = (0..8)
        .map(|k| {
            format!(
                "    if k == {k} {{\n        print(\"ramo numero {k} di otto\")\n        \
                 return {}\n    }}\n",
                k * 13 + 1
            )
        })
        .collect();
    let switch = format!(
        "fn pick(k: i64) -> i64 {{\n{arms}    return 0\n}}\nfn main() {{\n    var t = 0\n    \
         for i in 0..20 {{\n        t += pick(i % 9)\n    }}\n    print(t)\n}}\n"
    );
    let got = check("rami.koli", &switch, b"");
    assert_eq!(got.status.code(), Some(0), "{}", text(&got.stderr));

    // Posizione di un trap dopo caratteri di più byte e con fine riga di Windows.
    let wide = "fn main() {\r\n    var a = array(1, 0)\r\n    print(\"è €\") \r\n    \
                print(len(\"è €𝄞\") + a[5])\r\n}\r\n";
    let got = check("posizione è.koli", wide, b"");
    assert_eq!(got.status.code(), Some(101));
    let shown = text(&got.stderr);
    assert!(shown.contains("posizione è.koli:4:"), "{shown}");
    clean(&[&dir, &empty]);
}

fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .expect("cartella")
        .map(|e| e.expect("voce").file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

/// Errori sul file di uscita: messaggio chiaro, codice 2, niente file a metà.
#[test]
fn output_file() {
    let (dir, empty) = (fresh("uscita"), fresh("vuota uscita"));
    let one = source(&dir, "uno è.koli", "fn main() {\n    print(1)\n}\n");
    let two = source(&dir, "due.koli", "fn main() {\n    print(2)\n}\n");
    let waiting = source(
        &dir,
        "attesa.koli",
        "fn main() {\n    print(len(read_input()))\n}\n",
    );
    let exe = dir.join("programma con spazi è").with_extension(EXE);
    let run = |exe: &Path| text(&deadline(bare(exe, &empty), b"", "exe").stdout);

    // Un file già esistente si sostituisce.
    std::fs::write(&exe, b"vecchio").expect("file");
    build(&one, &exe, Engine::Fast);
    assert_eq!(run(&exe), "1\n");
    build(&two, &exe, Engine::Fast);
    assert_eq!(run(&exe), "2\n");
    let before = names(&dir);

    let refused = |args: &[&str], code: i32, message: &str| {
        let o = koli(args);
        let err = text(&o.stderr);
        assert_eq!(o.status.code(), Some(code), "{args:?}: {err}");
        assert!(err.contains(message), "{args:?}: {err}");
        assert_eq!(names(&dir), before, "{args:?}: la cartella è cambiata");
    };
    let one_s = str_of(&one);
    let other = dir.join("altro.koli");
    let wrong = if cfg!(windows) {
        "must end in .exe"
    } else {
        "cannot end in .koli"
    };
    refused(&["build", "--fast", one_s, "-o", str_of(&other)], 2, wrong);
    let missing = dir.join("non c'è").join("p").with_extension(EXE);
    refused(
        &["build", "--fast", one_s, "-o", str_of(&missing)],
        2,
        "does not exist",
    );
    let folder = dir.join("cartella.exe");
    std::fs::create_dir(&folder).expect("cartella");
    let o = koli(&["build", "--fast", one_s, "-o", str_of(&folder)]);
    assert_eq!(o.status.code(), Some(2), "{}", text(&o.stderr));
    assert!(text(&o.stderr).contains("is a folder"));
    std::fs::remove_dir(&folder).expect("cartella");
    let broken = source(&dir, "rotto.koli", "fn main() {\n    print(x)\n}\n");
    let before_broken = names(&dir);
    let o = koli(&[
        "build",
        "--fast",
        str_of(&broken),
        "-o",
        str_of(&dir.join("r").with_extension(EXE)),
    ]);
    assert_eq!(o.status.code(), Some(1));
    assert!(text(&o.stderr).contains("error[E03"), "{}", text(&o.stderr));
    assert_eq!(names(&dir), before_broken);
    std::fs::remove_file(&broken).expect("file");

    replaced(&dir, &empty, &exe, [&one, &waiting], &before);

    // Lo stesso sorgente dà lo stesso eseguibile.
    build(&two, &exe, Engine::Fast);
    let first = std::fs::read(&exe).expect("eseguibile");
    build(&two, &exe, Engine::Fast);
    assert_eq!(std::fs::read(&exe).expect("eseguibile"), first);
    clean(&[&dir, &empty]);
}

/// Aggiunge a un eseguibile una risorsa, come fa chi gli dà un'icona.
#[cfg(windows)]
fn add_resource(exe: &Path, bytes: &[u8]) {
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;
    #[link(name = "kernel32")]
    extern "system" {
        fn BeginUpdateResourceW(file: *const u16, delete: i32) -> *mut c_void;
        fn UpdateResourceW(
            update: *mut c_void,
            kind: *const u16,
            name: *const u16,
            language: u16,
            data: *const c_void,
            len: u32,
        ) -> i32;
        fn EndUpdateResourceW(update: *mut c_void, discard: i32) -> i32;
    }
    let path: Vec<u16> = exe.as_os_str().encode_wide().chain([0]).collect();
    let len = u32::try_from(bytes.len()).expect("lunghezza");
    // SAFETY: il percorso finisce con zero, `bytes` è vivo, e 10 (dati grezzi) e 1
    // sono numeri al posto di nomi, come prevede l'API.
    unsafe {
        let update = BeginUpdateResourceW(path.as_ptr(), 0);
        assert!(!update.is_null(), "{}", std::io::Error::last_os_error());
        let data = bytes.as_ptr().cast();
        let number = std::ptr::without_provenance::<u16>;
        let added = UpdateResourceW(update, number(10), number(1), 0, data, len);
        assert_ne!(added, 0, "{}", std::io::Error::last_os_error());
        let ended = EndUpdateResourceW(update, 0);
        assert_ne!(ended, 0, "{}", std::io::Error::last_os_error());
    }
}

/// Windows può mettere le risorse prima delle sezioni di koli, che così si spostano:
/// il programma deve ritrovare codice, dati, tipi e posizioni dei trap.
#[cfg(windows)]
#[test]
fn an_added_resource_changes_nothing() {
    let (dir, empty) = (fresh("risorse"), fresh("vuota risorse"));
    let src = "struct P {\n    name: str, n: [i64]\n}\nfn main() {\n    \
               var a = [P(name: \"è\" + \"€\", n: [1, 2])]\n    \
               push(mut a, P(name: \"b\", n: [3]))\n    print(a[0].name, len(a))\n    \
               print(a[len(read_input()) + 2].n[0])\n}\n";
    let program = source(&dir, "risorse.koli", src);
    let llvm = llvm_available().then_some(Engine::Llvm);
    for engine in [Engine::Fast].into_iter().chain(llvm) {
        let exe = dir.join("con icona").with_extension(EXE);
        build(&program, &exe, engine);
        let run = || deadline(bare(&exe, &empty), b"", "exe");
        let before = run();
        assert_eq!(before.status.code(), Some(101), "{}", text(&before.stderr));
        assert_eq!(text(&before.stdout), "è€2\n");
        // La seconda volta la sezione delle risorse c'è già, e cresce.
        for size in [5_000, 300_000] {
            add_resource(&exe, &vec![7; size]);
            let after = run();
            assert_eq!(after.status.code(), Some(101), "{}", text(&after.stderr));
            assert_eq!(after.stdout, before.stdout);
            assert_eq!(text(&after.stderr), text(&before.stderr));
        }
    }
    clean(&[&dir, &empty]);
}

/// Ciò che succede a una destinazione che esiste già: dipende dal sistema.
#[cfg(windows)]
fn replaced(dir: &Path, empty: &Path, exe: &Path, [one, waiting]: [&Path; 2], before: &[String]) {
    let refused = |args: &[&str], code: i32, message: &str| {
        let o = koli(args);
        let err = text(&o.stderr);
        assert_eq!(o.status.code(), Some(code), "{args:?}: {err}");
        assert!(err.contains(message), "{args:?}: {err}");
        assert_eq!(names(dir), *before, "{args:?}: la cartella è cambiata");
    };
    let one_s = str_of(one);
    // Di sola lettura: resta quello di prima.
    let bytes = std::fs::read(exe).expect("eseguibile");
    let mut permissions = std::fs::metadata(exe).expect("dati").permissions();
    permissions.set_readonly(true);
    std::fs::set_permissions(exe, permissions.clone()).expect("sola lettura");
    refused(
        &["build", "--fast", one_s, "-o", str_of(exe)],
        2,
        "in use or read-only",
    );
    assert_eq!(std::fs::read(exe).expect("eseguibile"), bytes);
    #[allow(clippy::permissions_set_readonly_false)]
    permissions.set_readonly(false);
    std::fs::set_permissions(exe, permissions).expect("di nuovo scrivibile");

    // In esecuzione: aspetta l'input finché non chiudiamo il suo stdin.
    build(waiting, exe, Engine::Fast);
    let bytes = std::fs::read(exe).expect("eseguibile");
    let mut child = bare(exe, empty)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()
        .expect("avvio");
    let o = koli(&["build", "--fast", one_s, "-o", str_of(exe)]);
    drop(child.stdin.take());
    child.wait().expect("fine");
    let err = text(&o.stderr);
    assert_eq!(o.status.code(), Some(2), "{err}");
    assert!(err.contains("in use"), "{err}");
    assert_eq!(std::fs::read(exe).expect("eseguibile"), bytes);
    assert_eq!(names(dir), *before, "è rimasto un file temporaneo");
}

/// Ciò che succede a una destinazione che esiste già: dipende dal sistema. Su Linux
/// si sostituisce il nome, non il file: anche uno di sola lettura, come fa `cc`, e
/// uno in esecuzione, che finisce con il suo codice.
#[cfg(unix)]
fn replaced(dir: &Path, empty: &Path, exe: &Path, [one, waiting]: [&Path; 2], before: &[String]) {
    use std::os::unix::fs::PermissionsExt;
    let run = |exe: &Path| text(&deadline(bare(exe, empty), b"", "exe").stdout);

    std::fs::set_permissions(exe, std::fs::Permissions::from_mode(0o444)).expect("permessi");
    build(one, exe, Engine::Fast);
    assert_eq!(run(exe), "1\n");
    let mode = std::fs::metadata(exe).expect("dati").permissions().mode();
    assert_eq!(mode & 0o500, 0o500, "non eseguibile: {mode:o}");

    build(waiting, exe, Engine::Fast);
    let mut child = bare(exe, empty)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("avvio");
    build(one, exe, Engine::Fast);
    let mut input = child.stdin.take().expect("stdin");
    input.write_all(b"abc").expect("scrittura");
    drop(input);
    let o = child.wait_with_output().expect("fine");
    assert_eq!((o.status.code(), text(&o.stdout)), (Some(0), "3\n".into()));
    assert_eq!(run(exe), "1\n");
    assert_eq!(names(dir), *before, "è rimasto un file temporaneo");
}

/// Un riquadro dello stack di alcuni MB: il codice deve toccarlo una pagina alla
/// volta, così finire lo stack dà il messaggio di `run` e non una scrittura altrove.
#[test]
fn huge_stack_frames() {
    huge(Engine::Fast);
    if llvm_available() {
        huge(Engine::Llvm);
    }
}

/// Ogni `print` ha il suo posto di 16 byte per argomento nel riquadro di `deep`: 32
/// da 4000 argomenti fanno 2 MB. Stanno in rami mai presi, che il compilatore non può
/// escludere, e gli argomenti sono zeri, che LLVM scrive in un colpo: con valori
/// diversi impiegherebbe minuti. La profondità è la lunghezza dell'input.
fn huge_program() -> String {
    let zeros = vec!["0"; 4000].join(", ");
    let body: String = (0..32)
        .map(|i| {
            format!(
                "    if n == {} {{\n        print({zeros})\n    }}\n",
                1000 + i
            )
        })
        .collect();
    format!(
        "fn deep(n: i64) -> i64 {{\n{body}    if n == 0 {{\n        return 7\n    }}\n    \
         return n * 1000 % (deep(n - 1) + 1)\n}}\nfn main() {{\n    \
         print(deep(len(read_input())))\n}}\n"
    )
}

fn huge(engine: Engine) {
    let (dir, empty) = (fresh("riquadro"), fresh("vuota riquadro"));
    let file = source(&dir, "riquadro.koli", &huge_program());
    let exe = file.with_extension(EXE);
    build(&file, &exe, engine);
    // Tre riquadri stanno nei 64 MB di stack, sessanta no.
    for (depth, fits) in [(3, true), (60, false)] {
        let input = vec![b'a'; depth];
        let mut run = Command::new(env!("CARGO_BIN_EXE_koli"));
        run.args(["run", str_of(&file)]);
        let want = deadline(run, &input, "run del riquadro");
        let got = deadline(bare(&exe, &empty), &input, "riquadro");
        let (out, err) = (text(&got.stdout), text(&got.stderr));
        assert_eq!(got.status, want.status, "{depth}: {err}");
        assert_eq!(out, text(&want.stdout), "{depth}");
        assert_eq!(
            without_thread_id(&got.stderr),
            without_thread_id(&want.stderr)
        );
        assert_eq!(got.status.success(), fits, "{depth}: {} {err}", got.status);
        assert_eq!(
            err.contains("overflowed its stack"),
            !fits,
            "{depth}: {err}"
        );
    }
    clean(&[&dir, &empty]);
}

/// Un `main` lunghissimo e senza cicli passa da LLVM senza ottimizzazioni: il codice è
/// diverso da quello di ogni altra prova, e deve collegarsi e dare lo stesso output.
#[test]
fn huge_main() {
    let body: String = (0..900)
        .map(|i| match i % 3 {
            0 => format!("    print(n * {i}, \" \", name(n + {i}))\n"),
            1 => format!(
                "    push(mut a, n + {i})\n    print(a[{}], \" \", x * 1.5)\n",
                i / 3
            ),
            _ => format!(
                "    s = s + name(a[{}])\n    print(len(s), slice(s, 0, 3))\n",
                i / 3
            ),
        })
        .collect();
    let program = format!(
        "fn name(n: i64) -> str {{\n    return \"name \" + to_str(n)\n}}\n\nfn main() {{\n    \
         let n = len(read_input())\n    let x = to_f64(n)\n    var a: [i64] = []\n    \
         var s = \"\"\n{body}    print(a[n * 1000])\n}}\n"
    );
    let (dir, empty) = (fresh("main lungo"), fresh("vuota main lungo"));
    let file = source(&dir, "lungo.koli", &program);
    let mut run = Command::new(env!("CARGO_BIN_EXE_koli"));
    run.args(["run", str_of(&file)]);
    let want = deadline(run, b"abc", "run del main lungo");
    assert_eq!(want.status.code(), Some(101), "{}", text(&want.stderr));
    let mut engines = vec![Engine::Fast];
    engines.extend(llvm_available().then_some(Engine::Llvm));
    for engine in engines {
        let exe = file.with_extension(EXE);
        build(&file, &exe, engine);
        let got = deadline(bare(&exe, &empty), b"abc", "main lungo");
        assert_eq!(got.status.code(), Some(101), "{}", text(&got.stderr));
        assert!(got.stdout == want.stdout, "output diverso");
    }
    clean(&[&dir, &empty]);
}

/// Ciò che esiste solo nell'eseguibile di Linux.
#[cfg(unix)]
mod linux {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    fn engines() -> Vec<Engine> {
        if llvm_available() {
            vec![Engine::Fast, Engine::Llvm]
        } else {
            vec![Engine::Fast]
        }
    }

    const HELLO: &str = "fn main() {\n    print(\"ciao è\")\n}\n";

    #[test]
    fn a_moved_file_still_runs() {
        for engine in engines() {
            let (dir, other) = (fresh("prima"), fresh("poi è qui"));
            let file = source(&dir, "ciao.koli", HELLO);
            let exe = dir.join("ciao");
            build(&file, &exe, engine);
            let moved = other.join("un nome con spazi è à");
            std::fs::rename(&exe, &moved).expect("spostamento");
            std::fs::remove_dir_all(&dir).expect("cartella");
            let o = deadline(bare(&moved, &other), b"", "spostato");
            let out = (o.status.code(), text(&o.stdout), text(&o.stderr));
            assert_eq!(out, (Some(0), "ciao è\n".into(), String::new()));
            // Anche chiamato con il solo nome, cercato nel `PATH`.
            let mut named = Command::new("/bin/sh");
            named
                .args(["-c", "exec \"un nome con spazi è à\""])
                .env_clear()
                .env("PATH", &other);
            let o = deadline(named, b"", "dal PATH");
            assert_eq!(text(&o.stdout), "ciao è\n", "{}", text(&o.stderr));
            clean(&[&other]);
        }
    }

    /// Il programma avviato dalla shell con le redirezioni date.
    fn shell(redirect: &str, program: &[&str]) -> Command {
        let mut command = Command::new("/bin/sh");
        command
            .arg("-c")
            .arg(format!("exec \"$0\" \"$@\" {redirect}"))
            .args(program);
        command
    }

    #[test]
    fn closed_standard_streams() {
        let dir = fresh("chiusi");
        let text_of = "fn main() {\n    let s = read_input()\n    print(len(s))\n    \
                       var a = array(1, 0)\n    print(a[len(s)])\n}\n";
        let file = source(&dir, "chiusi.koli", text_of);
        for engine in engines() {
            let exe = dir.join("chiusi");
            build(&file, &exe, engine);
            for redirect in ["<&-", ">&-", "2>&-", "<&- >&- 2>&-"] {
                for input in [&b""[..], b"x"] {
                    let koli = env!("CARGO_BIN_EXE_koli");
                    let run = shell(redirect, &[koli, "run", str_of(&file)]);
                    let want = deadline(run, input, redirect);
                    let got = deadline(shell(redirect, &[str_of(&exe)]), input, redirect);
                    assert_eq!(
                        (got.status, text(&got.stdout), text(&got.stderr)),
                        (want.status, text(&want.stdout), text(&want.stderr)),
                        "{redirect}"
                    );
                }
            }
        }
        clean(&[&dir]);
    }

    fn root() -> bool {
        std::fs::read_to_string("/proc/self/status")
            .expect("stato del processo")
            .lines()
            .any(|l| l.starts_with("Uid:") && l.split_whitespace().nth(1) == Some("0"))
    }

    /// Il programma avviato da chi non può scrivere: da amministratore si passa a
    /// `nobody`.
    fn unprivileged(program: &Path, cwd: &Path) -> Command {
        let mut command = if root() {
            let mut command = Command::new("setpriv");
            command
                .args(["--reuid=65534", "--regid=65534", "--clear-groups", "--"])
                .arg(program);
            command
        } else {
            Command::new(program)
        };
        command.current_dir(cwd);
        command
    }

    #[test]
    fn a_user_who_cannot_write() {
        // Fuori dalla cartella di compilazione, dove `nobody` può arrivare.
        let dir = std::env::temp_dir().join(format!("koli sola lettura {}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("cartella");
        let mode = |path: &Path, mode: u32| {
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).expect("permessi")
        };
        let file = source(&dir, "ciao.koli", HELLO);
        let exe = dir.join("ciao è");
        build(&file, &exe, Engine::Fast);
        let koli = dir.join("koli");
        std::fs::copy(env!("CARGO_BIN_EXE_koli"), &koli).expect("copia");
        mode(&file, 0o444);
        mode(&exe, 0o555);
        mode(&koli, 0o555);
        mode(&dir, 0o555);

        let o = deadline(unprivileged(&exe, &dir), b"", "senza permessi");
        let out = (o.status.code(), text(&o.stdout), text(&o.stderr));
        assert_eq!(out, (Some(0), "ciao è\n".into(), String::new()));
        // E `koli build` in quella cartella lo dice, senza lasciare file.
        let before = names(&dir);
        let mut command = unprivileged(&koli, &dir);
        command.args(["build", "--fast", "ciao.koli", "-o", "altro"]);
        let o = deadline(command, b"", "build senza permessi");
        let err = text(&o.stderr);
        assert_eq!(o.status.code(), Some(2), "{err}");
        assert!(err.contains("cannot write"), "{err}");
        assert_eq!(names(&dir), before);

        mode(&dir, 0o755);
        std::fs::remove_dir_all(&dir).expect("pulizia");
    }

    /// Le parole in coda all'eseguibile: inizio nel file, poi costanti, posti, fine.
    fn tail(exe: &[u8]) -> [u64; 4] {
        let words = &exe[exe.len() - 40..];
        std::array::from_fn(|i| {
            u64::from_le_bytes(words[8 * i..8 * i + 8].try_into().expect("8 byte"))
        })
    }

    #[test]
    fn memory_is_never_writable_and_executable() {
        let dir = fresh("mappe");
        let program = "fn main() {\n    var v = array(8, 0)\n    par for i in 0..8, part in mut v \
                       by 1 {\n        part[0] = i\n    }\n    print(len(read_input()) + v[7])\n}\n";
        let file = source(&dir, "mappe.koli", program);
        for engine in engines() {
            let exe = dir.join("mappe è con spazi");
            build(&file, &exe, engine);
            let [payload, constants, slots, end] = tail(&std::fs::read(&exe).expect("lettura"));
            let mut child = bare(&exe, &dir)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .expect("avvio");
            // Il tempo di caricarsi e di fermarsi su `read_input`.
            std::thread::sleep(Duration::from_secs(1));
            let maps = std::fs::read_to_string(format!("/proc/{}/maps", child.id()))
                .expect("mappe del processo");
            let lines: Vec<Vec<&str>> = maps
                .lines()
                .map(|l| l.split_whitespace().collect())
                .collect();
            for line in &lines {
                let protection = line[1];
                assert!(
                    !(protection.contains('w') && protection.contains('x')),
                    "scrivibile ed eseguibile: {line:?}"
                );
            }
            let number = |s: &str| u64::from_str_radix(s, 16).expect("numero esadecimale");
            let of_file = |protection: &str, offset: u64| {
                lines
                    .iter()
                    .find(|l| {
                        l[1] == protection
                            && number(l[2]) == offset
                            && l.last().is_some_and(|n| n.ends_with("spazi"))
                    })
                    .unwrap_or_else(|| panic!("manca {protection} a {offset:x}:\n{maps}"))
            };
            let code = of_file("r-xp", payload);
            of_file("r--p", payload + constants);
            let start = number(code[0].split('-').next().expect("inizio"));
            // I posti: memoria anonima e scrivibile subito dopo le costanti.
            let writable = lines.iter().any(|l| {
                let (from, to) = l[0].split_once('-').expect("intervallo");
                l[1] == "rw-p" && number(from) <= start + slots && number(to) >= start + end
            });
            assert!(writable, "mancano i posti:\n{maps}");

            let mut input = child.stdin.take().expect("stdin");
            input.write_all(b"abc").expect("scrittura");
            drop(input);
            let o = child.wait_with_output().expect("fine");
            assert_eq!((o.status.code(), text(&o.stdout)), (Some(0), "10\n".into()));
        }
        clean(&[&dir]);
    }

    /// Il messaggio per un file a cui manca il programma.
    const DAMAGED: &str = "koli: invalid executable: the program in it is missing or damaged \
                           (was the file truncated or stripped?)\n";

    #[test]
    fn needs_only_glibc() {
        let dir = fresh("dipendenze");
        let file = source(&dir, "ciao.koli", HELLO);
        let exe = dir.join("ciao");
        build(&file, &exe, Engine::Fast);
        let mut ldd = Command::new("ldd");
        ldd.arg(&exe);
        let o = deadline(ldd, b"", "ldd");
        let shown = text(&o.stdout);
        assert!(shown.contains("libc.so.6"), "{shown}{}", text(&o.stderr));
        // Ogni riga comincia con il nome di una libreria: solo quelle di glibc.
        let known = [
            "linux-vdso.so",
            "libc.so",
            "libm.so",
            "libdl.so",
            "libpthread.so",
            "/lib64/ld-linux",
        ];
        for line in shown.lines() {
            let name = line.split_whitespace().next().unwrap_or("");
            assert!(known.iter().any(|k| name.starts_with(k)), "{shown}");
        }
        clean(&[&dir]);
    }

    #[test]
    fn refuses_a_truncated_or_stripped_file() {
        let dir = fresh("rovinati");
        let file = source(&dir, "ciao.koli", HELLO);
        let exe = dir.join("ciao");
        build(&file, &exe, Engine::Fast);
        let bytes = std::fs::read(&exe).expect("lettura");
        let [payload, ..] = tail(&bytes);
        let refused = |what: &str| {
            let o = deadline(bare(&exe, &dir), b"", what);
            assert_eq!(o.status.code(), Some(1), "{what}: {}", o.status);
            assert_eq!(text(&o.stderr), DAMAGED, "{what}");
        };
        // Senza l'ultimo byte, a metà del codice, e senza niente dopo il programma
        // base.
        let payload = payload as usize;
        for short in [bytes.len() - 1, payload + 100, payload] {
            std::fs::write(&exe, &bytes[..short]).expect("scrittura");
            refused(&format!("troncato a {short}"));
        }
        std::fs::write(&exe, &bytes).expect("scrittura");
        let mut strip = Command::new("strip");
        strip.arg(&exe);
        let o = deadline(strip, b"", "strip");
        assert!(o.status.success(), "{}", text(&o.stderr));
        refused("dopo strip");
        clean(&[&dir]);
    }
}
