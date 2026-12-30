//! Esegue il binario `koli` su ogni file di `tests/ok`, `tests/err` e `tests/trap`.

#[path = "random/bounds.rs"]
mod bounds;
mod random;
#[path = "random/ranges.rs"]
mod ranges;

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

fn koli(args: &[&str], file: &Path) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_koli"));
    command.args(args).arg(file);
    let what = format!("koli {args:?} {}", file.display());
    deadline(command, limit(), &what)
}

/// Oltre questo tempo il processo è considerato bloccato e il test fallisce.
/// Con `KOLI_ENGINE=llvm` tutta la suite passa dal secondo motore.
fn second_engine() -> bool {
    std::env::var("KOLI_ENGINE").is_ok_and(|v| v == "llvm")
}

/// Il ciclo vettoriale scritto a mano c'è solo con Cranelift.
fn simd_count(n: u64) -> u64 {
    if second_engine() {
        0
    } else {
        n
    }
}

/// LLVM ottimizza i programmi enormi in decine di secondi.
fn limit() -> Duration {
    Duration::from_secs(if second_engine() { 240 } else { 30 })
}

fn deadline(command: Command, limit: Duration, what: &str) -> Output {
    deadline_with_input(command, None, limit, what)
}

/// Un posto fra i processi vivi, quando `KOLI_TEST_WORKERS` ne fissa il numero:
/// alcuni test ne lanciano molti insieme, e il tetto vale per tutta la suite.
struct Slot;

static RUNNING: (Mutex<usize>, Condvar) = (Mutex::new(0), Condvar::new());

impl Slot {
    fn take() -> Option<Slot> {
        let most: usize = std::env::var("KOLI_TEST_WORKERS").ok()?.parse().ok()?;
        let (running, freed) = &RUNNING;
        let mut running = running.lock().unwrap_or_else(|e| e.into_inner());
        while *running >= most.max(1) {
            running = freed.wait(running).unwrap_or_else(|e| e.into_inner());
        }
        *running += 1;
        Some(Slot)
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        let (running, freed) = &RUNNING;
        *running.lock().unwrap_or_else(|e| e.into_inner()) -= 1;
        freed.notify_one();
    }
}

/// Senza `input` lo standard input è vuoto; con `input` lo scrive un thread a parte.
fn deadline_with_input(
    mut command: Command,
    input: Option<&[u8]>,
    limit: Duration,
    what: &str,
) -> Output {
    fn drain(mut pipe: impl Read + Send + 'static) -> std::thread::JoinHandle<Vec<u8>> {
        std::thread::spawn(move || {
            let mut bytes = Vec::new();
            pipe.read_to_end(&mut bytes).expect("lettura dell'output");
            bytes
        })
    }
    // Il limite di tempo parte dopo l'attesa del posto.
    let _slot = Slot::take();
    let mut child = command
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("avvio di koli");
    let writer = input.map(|bytes| {
        let mut pipe = child.stdin.take().expect("stdin");
        let bytes = bytes.to_vec();
        // Il programma può non leggere: un errore di scrittura non interessa.
        std::thread::spawn(move || {
            let _ = pipe.write_all(&bytes);
        })
    });
    let stdout = drain(child.stdout.take().expect("stdout"));
    let stderr = drain(child.stderr.take().expect("stderr"));
    let start = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().expect("attesa") {
            break status;
        }
        if start.elapsed() > limit {
            let _ = child.kill();
            panic!("{what}: non termina entro {limit:?}");
        }
        std::thread::sleep(Duration::from_millis(2));
    };
    if let Some(writer) = writer {
        writer.join().expect("stdin");
    }
    Output {
        status,
        stdout: stdout.join().expect("stdout"),
        stderr: stderr.join().expect("stderr"),
    }
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).replace("\r\n", "\n")
}

fn files(dir: &str) -> Vec<PathBuf> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join(dir);
    let mut out: Vec<PathBuf> = std::fs::read_dir(dir)
        .expect("cartella dei test")
        .map(|e| e.expect("voce").path())
        .filter(|p| p.extension().is_some_and(|x| x == "koli"))
        .collect();
    out.sort();
    assert!(!out.is_empty(), "nessun file di test");
    out
}

/// Un file per thread libero; raccoglie tutti i fallimenti.
fn each(dir: &str, test: impl Fn(&Path) -> Result<(), String> + Sync) {
    parallel(files(dir), test);
}

fn parallel(files: Vec<PathBuf>, test: impl Fn(&Path) -> Result<(), String> + Sync) {
    let next = AtomicUsize::new(0);
    let failures = Mutex::new(Vec::new());
    // `KOLI_TEST_WORKERS` li limita quando sul PC si sta anche misurando.
    let workers = std::env::var("KOLI_TEST_WORKERS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or_else(|| std::thread::available_parallelism().map_or(4, |n| n.get()));
    std::thread::scope(|s| {
        for _ in 0..workers {
            s.spawn(|| {
                while let Some(f) = files.get(next.fetch_add(1, Ordering::Relaxed)) {
                    if let Err(e) = test(f) {
                        failures
                            .lock()
                            .expect("lock")
                            .push(format!("{}: {e}", f.display()));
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

/// Opzioni di `run` con cui ogni programma deve dare lo stesso risultato.
fn modes(f: &Path) -> Vec<Vec<&'static str>> {
    let src = std::fs::read_to_string(f).expect("lettura");
    let mut modes = vec![vec![], vec!["--no-opt"], vec!["--check-memory"]];
    if src.contains("par for") {
        for t in ["1", "2", "12"] {
            modes.push(vec!["--threads", t]);
            modes.push(vec!["--threads", t, "--no-opt"]);
        }
    }
    modes
}

fn run(f: &Path, first: &[&str], mode: &[&str]) -> Output {
    let args: Vec<&str> = first.iter().chain(mode).copied().collect();
    koli(&args, f)
}

/// Toglie `simd=N`, che dipende dalle opzioni, dalla riga delle statistiche.
fn without_simd(err: &str) -> String {
    match err.split_once(" simd=") {
        Some((head, tail)) => {
            let rest = tail.trim_start_matches(|c: char| c.is_ascii_digit());
            format!("{head}{rest}")
        }
        None => err.to_string(),
    }
}

/// La riga delle statistiche senza `simd=N`, divisa in blocchi allocati e il resto.
fn split_allocs(err: &str) -> (u64, String) {
    let err = without_simd(err);
    let Some((head, tail)) = err.split_once("allocs=") else {
        return (0, err);
    };
    let digits = tail.trim_start_matches(|c: char| c.is_ascii_digit());
    let n = tail[..tail.len() - digits.len()].parse().unwrap_or(0);
    (n, format!("{head}{digits}"))
}

/// Vero se le statistiche con ottimizzazione concordano con quelle di `--no-opt`.
/// L'ottimizzazione può solo risparmiare blocchi: `s + slice(...)` non crea la fetta.
/// Unica eccezione, non per questi confronti: un ciclo su `split(s)` o `fields(s)` che
/// allunga `s` lo copia una volta.
fn agrees(fast: &str, slow: &str) -> bool {
    let (fast, slow) = (split_allocs(fast), split_allocs(slow));
    fast.0 <= slow.0 && fast.1 == slow.1
}

/// Prima riga: `// CODICE [riga:col]`.
fn expectation(f: &Path) -> (String, Option<String>) {
    let src = std::fs::read_to_string(f).expect("lettura");
    let mut words = src
        .lines()
        .next()
        .expect("file vuoto")
        .strip_prefix("// ")
        .expect("manca il commento atteso")
        .split_whitespace();
    let code = words.next().expect("codice").to_string();
    (code, words.next().map(String::from))
}

#[test]
fn ok() {
    each("ok", |f| {
        let want = text(&std::fs::read(f.with_extension("out")).map_err(|e| e.to_string())?);
        // Uguali fra le modalità ottimizzate e fra quelle con `--no-opt`.
        let mut first_stats = [None, None];
        for mode in modes(f) {
            let o = run(f, &["run", "--stats"], &mode);
            let (out, err) = (text(&o.stdout), text(&o.stderr));
            if o.status.code() != Some(0) {
                return Err(format!("{mode:?}: uscita {:?}: {err}", o.status.code()));
            }
            if out != want {
                return Err(format!("{mode:?}: output {out:?}, atteso {want:?}"));
            }
            let stats = err.trim().to_string();
            if !stats.starts_with("stats allocs=") || !stats.contains(" live=0 ") {
                return Err(format!("{mode:?}: statistiche: {stats:?}"));
            }
            // `simd=N` dipende da `--no-opt`: il resto deve coincidere.
            let stats = without_simd(&stats);
            let group = usize::from(mode.contains(&"--no-opt"));
            if *first_stats[group].get_or_insert_with(|| stats.clone()) != stats {
                return Err(format!("{mode:?}: statistiche diverse: {stats:?}"));
            }
        }
        if let [Some(fast), Some(slow)] = &first_stats {
            if !agrees(fast, slow) {
                return Err(format!("statistiche: {fast:?} contro {slow:?}"));
            }
        }
        Ok(())
    });
}

/// Quanti file per processo: la riga di comando di Windows è corta, e con qualche
/// processo insieme si usano più core.
const PER_PROCESS: usize = 64;

/// `koli` su molti file di `dir`, chiamati per nome, a gruppi: l'uscita di ogni
/// gruppo, che deve finire con codice 1.
fn in_groups(dir: &Path, args: &[&str], names: &[String]) -> Vec<Output> {
    let groups: Vec<&[String]> = names.chunks(PER_PROCESS).collect();
    std::thread::scope(|s| {
        let running: Vec<_> = groups
            .iter()
            .map(|group| {
                s.spawn(move || {
                    let mut command = Command::new(env!("CARGO_BIN_EXE_koli"));
                    command.current_dir(dir).args(args).args(*group);
                    let what = format!("koli {args:?} {}...", group[0]);
                    let o = deadline(command, limit(), &what);
                    assert_eq!(o.status.code(), Some(1), "{what}: {}", text(&o.stderr));
                    o
                })
            })
            .collect();
        running
            .into_iter()
            .map(|r| r.join().expect("gruppo"))
            .collect()
    })
}

#[test]
fn err() {
    let files = files("err");
    let dir = files[0].parent().expect("cartella");
    let names: Vec<String> = files
        .iter()
        .map(|f| f.file_name().expect("nome").to_string_lossy().into_owned())
        .collect();

    // Di ogni file, le righe JSON che lo riguardano.
    let mut json: Vec<Vec<String>> = vec![Vec::new(); names.len()];
    let mut last = 0;
    for o in in_groups(dir, &["check", "--json"], &names) {
        for line in text(&o.stdout).lines() {
            let fields = object(line).unwrap_or_else(|e| panic!("{e}: {line}"));
            let Some((key, Json::Str(name))) = fields.first() else {
                panic!("manca il file: {line}");
            };
            assert_eq!(key, "file", "{line}");
            let k = names.iter().position(|n| n == name).expect("file noto");
            // Un gruppo di righe per file, nell'ordine dato.
            assert!(k >= last, "righe fuori ordine: {line}");
            last = k;
            let prefix = format!("{{\"file\":\"{name}\",");
            let rest = line
                .strip_prefix(&prefix)
                .expect("il file è il primo campo");
            json[k].push(format!("{{{rest}"));
        }
    }
    // `run` rifiuta gli stessi file e usa il formato testuale.
    let mut shown: Vec<Option<String>> = vec![None; names.len()];
    let mut exits: Vec<Option<String>> = vec![None; names.len()];
    for o in in_groups(dir, &["run", "--refuse"], &names) {
        assert!(o.stdout.is_empty(), "{}", text(&o.stdout));
        for line in text(&o.stderr).lines() {
            if let Some(rest) = line.strip_prefix("exit ") {
                let (code, name) = rest.split_once(' ').expect("esito e file");
                let k = names.iter().position(|n| n == name).expect("file noto");
                exits[k] = Some(code.to_string());
            }
            let Some(rest) = line.strip_prefix("error[") else {
                continue;
            };
            let (code, at) = rest.split_once("] ").expect("codice");
            let name = at.split(':').next().expect("file");
            let k = names.iter().position(|n| n == name).expect("file noto");
            shown[k].get_or_insert_with(|| code.to_string());
        }
    }

    let mut failures = Vec::new();
    for (k, f) in files.iter().enumerate() {
        let (code, at) = expectation(f);
        let lines = &json[k];
        let out = lines.join("\n");
        let mut fail = |what: String| failures.push(format!("{}: {what}", names[k]));
        // Ogni riga, non solo la prima, è un oggetto con i campi giusti.
        lines.iter().for_each(|line| {
            check_fields(line);
        });
        let Some(line) = lines.first() else {
            fail("nessun errore".to_string());
            continue;
        };
        let first = object(line).expect("appena controllata");
        if get(&first, "code") != Some(&Json::Str(code.clone())) {
            fail(format!("atteso {code}, ottenuto {out}"));
        }
        if let Some(at) = at {
            let (l, c) = at.split_once(':').expect("riga:col");
            let pos = |k| match get(&first, k) {
                Some(Json::Num(n)) => n.to_string(),
                _ => String::new(),
            };
            if pos("line") != l || pos("col") != c {
                fail(format!("attesa posizione {at}, ottenuto {out}"));
            }
        }
        if shown[k].as_ref() != Some(&code) || exits[k].as_deref() != Some("1") {
            fail(format!("run: uscita {:?}, errore {:?}", exits[k], shown[k]));
        }
    }
    assert!(
        failures.is_empty(),
        "{} su {} falliti:\n{}",
        failures.len(),
        files.len(),
        failures.join("\n")
    );
}

/// Quattro casi di T03 non sono un indice: il messaggio dice quale.
#[test]
fn trap_messages() {
    for (k, (body, msg)) in [
        ("print(slice(s, 1, n))", "slice out of range"),
        ("print(slice(s, 1, n) + s)", "slice out of range"),
        (
            "var a = [n]\n    let x = pop(mut a)\n    print(x)\n    let y = pop(mut a)\n    print(y)",
            "`pop` on an empty array",
        ),
        ("print(chr(n * 29))", "`chr` needs a number from 0 to 255"),
        (
            "print(len(split(s, slice(s, 0, n - 9))))",
            "`split` needs a separator that is not empty",
        ),
        ("print(s[n])", "index out of bounds"),
        (
            "var a = array(n, 0)\n    par for i in 0..n, row in mut a by 1 {\n        row[0] = len(slice(s, i, n))\n    }",
            "slice out of range",
        ),
    ]
    .iter()
    .enumerate()
    {
        let src = format!(
            "use env\n\nfn main() {{\n    let n = len(env.args()) + 9\n    let s = \"abc\"\n    {body}\n}}\n"
        );
        let f = temp(&format!("trap_message_{k}.koli"), &src);
        for mode in modes(&f) {
            let o = run(&f, &["run"], &mode);
            let err = text(&o.stderr);
            assert_eq!(o.status.code(), Some(101), "{err}");
            assert!(err.starts_with("trap[T03] "), "{err}");
            assert!(err.trim_end().ends_with(&format!(": {msg}")), "{err}");
        }
    }
}

#[test]
fn trap() {
    each("trap", |f| {
        let (code, at) = expectation(f);
        let at = at.map_or(String::new(), |a| format!("{a}: "));
        for mode in modes(f) {
            let o = run(f, &["run"], &mode);
            let err = text(&o.stderr);
            if o.status.code() != Some(101) {
                return Err(format!("{mode:?}: uscita {:?}: {err}", o.status.code()));
            }
            if !err.starts_with(&format!("trap[{code}] ")) || !err.contains(&at) {
                return Err(format!("{mode:?}: atteso {code} {at}, ottenuto {err}"));
            }
            if f.ends_with("print_then_trap.koli") && text(&o.stdout) != "7\n" {
                return Err(format!(
                    "{mode:?}: l'output precedente al trap è andato perso"
                ));
            }
        }
        Ok(())
    });
}

#[derive(Debug, PartialEq)]
enum Json {
    Str(String),
    Num(u64),
    Null,
}

fn get<'a>(o: &'a [(String, Json)], key: &str) -> Option<&'a Json> {
    o.iter().find(|(k, _)| k == key).map(|(_, v)| v)
}

/// Parser JSON minimo e rigoroso per un oggetto piatto: stringhe, interi, `null`.
fn object(line: &str) -> Result<Vec<(String, Json)>, String> {
    fn expect(c: &mut std::str::Chars, want: char) -> Result<(), String> {
        match c.next() {
            Some(x) if x == want => Ok(()),
            x => Err(format!("JSON: atteso {want:?}, trovato {x:?}")),
        }
    }
    fn string(c: &mut std::str::Chars) -> Result<String, String> {
        let mut s = String::new();
        loop {
            match c.next().ok_or("stringa non chiusa")? {
                '"' => return Ok(s),
                '\\' => match c.next().ok_or("escape troncato")? {
                    x @ ('"' | '\\' | '/') => s.push(x),
                    'n' => s.push('\n'),
                    'r' => s.push('\r'),
                    't' => s.push('\t'),
                    'u' => {
                        let hex: String = c.by_ref().take(4).collect();
                        let n = u32::from_str_radix(&hex, 16).map_err(|e| e.to_string())?;
                        s.push(char::from_u32(n).ok_or("escape unicode")?);
                    }
                    x => return Err(format!("escape non valido {x}")),
                },
                x if (x as u32) < 0x20 => return Err("carattere di controllo".into()),
                x => s.push(x),
            }
        }
    }
    let mut c = line.chars();
    let mut out = Vec::new();
    expect(&mut c, '{')?;
    loop {
        expect(&mut c, '"')?;
        let key = string(&mut c)?;
        expect(&mut c, ':')?;
        let rest = c.as_str();
        let value = if let Some(r) = rest.strip_prefix('"') {
            c = r.chars();
            Json::Str(string(&mut c)?)
        } else if let Some(r) = rest.strip_prefix("null") {
            c = r.chars();
            Json::Null
        } else {
            let n = rest
                .find(|x: char| !x.is_ascii_digit())
                .unwrap_or(rest.len());
            c = rest[n..].chars();
            Json::Num(rest[..n].parse().map_err(|_| format!("valore in {rest}"))?)
        };
        out.push((key, value));
        match c.next() {
            Some(',') => {}
            Some('}') if c.as_str().is_empty() => return Ok(out),
            x => return Err(format!("JSON: dopo il valore trovato {x:?}")),
        }
    }
}

fn check_fields(line: &str) -> Vec<(String, Json)> {
    let o = object(line).unwrap_or_else(|e| panic!("{e}: {line}"));
    let keys: Vec<&str> = o.iter().map(|(k, _)| k.as_str()).collect();
    assert_eq!(
        keys,
        ["code", "line", "col", "end_line", "end_col", "msg", "help"],
        "{line}"
    );
    for (k, v) in &o {
        let ok = match k.as_str() {
            "code" | "msg" => matches!(v, Json::Str(_)),
            "help" => matches!(v, Json::Str(_) | Json::Null),
            _ => matches!(v, Json::Num(n) if *n >= 1),
        };
        assert!(ok, "campo {k} errato: {line}");
    }
    o
}

/// Il formato di tutti i file di `tests/err` lo controlla `err`.
#[test]
fn json() {
    // Più errori, un oggetto per riga; `col` conta caratteri, `end_col` è esclusa.
    let f = temp("json.koli", "fn main() {\n    let é = 1\n}\n");
    let o = koli(&["check", "--json"], &f);
    let first = check_fields(text(&o.stdout).lines().next().expect("errore"));
    assert_eq!(get(&first, "col"), Some(&Json::Num(9)));
    assert_eq!(get(&first, "end_col"), Some(&Json::Num(10)));
    let f = temp(
        "json2.koli",
        "fn main() {\n    print(nome + 1) // è\n    print(\n  altro)\n}\n",
    );
    let out = text(&koli(&["check", "--json"], &f).stdout);
    let lines: Vec<_> = out.lines().map(check_fields).collect();
    assert_eq!(lines.len(), 2, "{out}");
    assert_eq!(get(&lines[1], "line"), Some(&Json::Num(4)));
    assert_eq!(get(&lines[1], "col"), Some(&Json::Num(3)));
    assert_eq!(get(&lines[1], "end_col"), Some(&Json::Num(8)));
    // Messaggi con virgolette e barre rovesciate restano JSON valido.
    for src in ["fn main() { \"x\" }", "fn main() { \\ }"] {
        let out = text(&koli(&["check", "--json"], &temp("json3.koli", src)).stdout);
        check_fields(out.lines().next().expect("errore"));
    }
    // Un file che non si legge è una riga come le altre; l'uscita resta 2.
    let bytes = temp("json4.koli", "");
    std::fs::write(&bytes, [0xff, 0xfe]).expect("scrittura");
    for f in [Path::new("non-esiste.koli"), &bytes] {
        let o = koli(&["check", "--json"], f);
        let line = check_fields(text(&o.stdout).trim());
        assert_eq!(get(&line, "code"), Some(&Json::Str("E0902".into())));
        assert_eq!((o.status.code(), o.stderr.len()), (Some(2), 0));
        let name = Json::Str(f.to_str().expect("UTF-8").into());
        let o = koli(&["check", "--json", "examples/sudoku.koli"], f);
        let out = text(&o.stdout);
        let found = out
            .lines()
            .filter(|l| get(&object(l).expect("JSON"), "file") == Some(&name));
        assert_eq!((o.status.code(), found.count()), (Some(2), 1));
    }
}

fn temp(name: &str, content: &str) -> PathBuf {
    let p = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    std::fs::write(&p, content).expect("scrittura");
    p
}

#[test]
fn cli() {
    let good = temp("cli.koli", "fn main() {\n    print(1)\n}\n");
    let code = |args: &[&str]| koli(args, &good).status.code();
    assert_eq!(code(&["check"]), Some(0));
    assert_eq!(code(&["check", "--json"]), Some(0));
    assert_eq!(code(&["run", "--threads", "256", "--no-opt"]), Some(0));
    assert!(koli(&["check", "--json"], &good).stdout.is_empty());
    for bad in [
        &["build"][..],
        &["run", "--json"],
        &["check", "--time"],
        &["check", "--no-opt"],
        &["check", "--check-memory"],
        &["check", "--threads", "2"],
        &["run", "--threads"],
        &["run", "--threads", "0"],
        &["run", "--threads", "257"],
        &["run", "--threads", "x"],
    ] {
        assert_eq!(code(bad), Some(2), "{bad:?}");
    }
    assert_eq!(
        koli(&["run"], Path::new("non-esiste.koli")).status.code(),
        Some(2)
    );
    // Più file in un solo `check`: basta uno sbagliato, e uno che manca.
    let bad = temp("cli_bad.koli", "fn main() {\n    print(x)\n}\n");
    let (g, b) = (good.to_str().expect("UTF-8"), bad.to_str().expect("UTF-8"));
    let both = koli(&["check", g, g], &good);
    assert_eq!((both.status.code(), both.stdout.len()), (Some(0), 0));
    assert_eq!(koli(&["check", g, b], &good).status.code(), Some(1));
    assert_eq!(
        koli(&["check", "non-esiste.koli", b], &good).status.code(),
        Some(2)
    );
    let shown = text(&koli(&["check", b, g], &bad).stderr);
    assert_eq!(shown.matches("error[E0301]").count(), 2, "{shown}");
    assert_eq!(shown.matches("cli_bad.koli:2:11:").count(), 2, "{shown}");
    // Con più file la riga JSON dice di quale parla, e il nome è una stringa JSON.
    let listed = text(&koli(&["check", "--json", g, b], &good).stdout);
    let line = object(listed.trim()).unwrap_or_else(|e| panic!("{e}: {listed}"));
    assert_eq!(get(&line, "file"), Some(&Json::Str(b.to_string())));
    // `run` e `build` vogliono un file solo.
    assert_eq!(code(&["run", g]), Some(2));
    assert_eq!(code(&["build", g]), Some(2));

    let o = koli(&["run", "--time", "--stats"], &good);
    let err = text(&o.stderr);
    let lines: Vec<&str> = err.lines().collect();
    assert_eq!(text(&o.stdout), "1\n");
    assert!(lines[0].starts_with("time frontend_us="), "{err}");
    assert!(lines[0].contains(" codegen_us=") && lines[0].contains(" run_us="));
    assert_eq!(lines[1], "stats allocs=0 live=0 simd=0");
}

/// Input ostili: un errore o il risultato giusto, mai un crash.
#[test]
fn hostile() {
    let run = |name: &str, src: String| {
        let o = koli(&["run"], &temp(name, &src));
        (o.status.code(), text(&o.stdout), text(&o.stderr))
    };
    let main = |body: String| format!("fn main() {{\n{body}\n}}\n");
    let nest = |open: &str, mid: &str, close: &str, n: usize| {
        format!("{}{mid}{}", open.repeat(n), close.repeat(n))
    };
    let deep = [
        main(format!("print({})", nest("(", "1", ")", 100_000))),
        main(format!("print({}true)", "not ".repeat(100_000))),
        main(format!("print({}x)", "- ".repeat(100_000))),
        main(nest("if true {\n", "", "}\n", 100_000)),
        main(format!(
            "print({})",
            nest("to_i64(to_f64(", "1", "))", 10_000)
        )),
        main(format!("print({})", nest("a[", "0", "]", 10_000))),
    ];
    // Ogni caso è un processo a sé, e girano insieme: un caso fallito fa fallire
    // il test quando il gruppo finisce.
    std::thread::scope(|s| {
        for (i, src) in deep.into_iter().enumerate() {
            s.spawn(move || {
                let (code, _, err) = run(&format!("deep{i}.koli"), src);
                assert_eq!(code, Some(1), "caso {i}: {err}");
                assert!(err.starts_with("error[E0202]"), "caso {i}: {err}");
            });
        }
        s.spawn(move || {
            // Entro il limite di 256 (il corpo di `main` è il primo livello).
            let (code, out, err) = run(
                "d255.koli",
                main(format!("print({})", nest("(", "1", ")", 254))),
            );
            assert_eq!((code, out.as_str()), (Some(0), "1\n"), "{err}");
        });
        s.spawn(move || {
            let (code, _, err) = run("b256.koli", main(nest("if true {\n", "", "}\n", 255)));
            assert_eq!(code, Some(0), "{err}");
        });
        s.spawn(move || {
            let (code, _, err) = run("b257.koli", main(nest("if true {\n", "", "}\n", 256)));
            assert_eq!(code, Some(1), "{err}");
        });
        s.spawn(move || {
            // Catene lunghe: non sono annidamento e non devono esaurire lo stack.
            let (code, out, err) = run(
                "sum.koli",
                main(format!("print(0{})", " + 1".repeat(20_000))),
            );
            assert_eq!((code, out.as_str()), (Some(0), "20000\n"), "{err}");
        });
        s.spawn(move || {
            let (code, out, err) = run(
                "and.koli",
                main(format!("print(true{})", " and true".repeat(5_000))),
            );
            assert_eq!((code, out.as_str()), (Some(0), "true\n"), "{err}");
        });
        s.spawn(move || {
            let (code, out, err) = run(
                "elif.koli",
                main(format!(
                    "if false {{\n}}{} else {{\nprint(2)\n}}",
                    " else if false {\n}".repeat(5_000)
                )),
            );
            assert_eq!((code, out.as_str()), (Some(0), "2\n"), "{err}");
        });
        // Struct ostili: raddoppi, catene, cicli lunghi e moltissimi campi.
        let structs = |body: String| format!("{body}fn main() {{\n}}\n");
        let mut doubling = "struct S0 { a: i64 }\n".to_string();
        let mut chain = "struct S0 { a: i64 }\n".to_string();
        let mut cycle = "struct S0 { a: S20000 }\n".to_string();
        for k in 1..=64 {
            doubling += &format!("struct S{k} {{ a: S{0}, b: S{0} }}\n", k - 1);
        }
        for k in 1..=50_000 {
            chain += &format!("struct S{k} {{ a: S{} }}\n", k - 1);
        }
        for k in 1..=20_000 {
            cycle += &format!("struct S{k} {{ a: S{} }}\n", k - 1);
        }
        let fields: String = (0..100_000).map(|k| format!("g{k}: i64, ")).collect();
        for (name, body, want) in [
            ("doubling.koli", doubling, "error[E0407]"),
            ("cycle.koli", cycle, "error[E0406]"),
            (
                "fields.koli",
                format!("struct S {{ {fields} }}\n"),
                "error[E0407]",
            ),
            (
                // Il costruttore che li nomina tutti non deve costare un tempo quadratico.
                "ctor.koli",
                format!(
                    "struct S {{ {fields} }}\nfn use_it() {{\n    let s = S({})\n}}\n",
                    (0..100_000)
                        .map(|k| format!("g{k}: 1"))
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
                "error[E0407]",
            ),
        ] {
            s.spawn(move || {
                let (code, _, err) = run(name, structs(body));
                assert_eq!(code, Some(1), "{name}: {err}");
                assert!(err.starts_with(want), "{name}: {err}");
                assert_eq!(err.matches("error[").count(), 1, "{name}: {err}");
            });
        }
        s.spawn(move || {
            let (code, _, err) = run("chain.koli", structs(chain));
            assert_eq!(code, Some(0), "{err}");
        });
        s.spawn(move || {
            let (code, out, err) = run(
                "concat.koli",
                main(format!("print(len(\"a\"{}))", " + \"a\"".repeat(20_000))),
            );
            assert_eq!((code, out.as_str()), (Some(0), "20001\n"), "{err}");
        });
        for (i, src) in ["", "(", "fn", "fn main(", "}}}}", "fn main() {", "\u{0}"]
            .into_iter()
            .enumerate()
        {
            s.spawn(move || {
                let (code, _, err) = run(&format!("junk{i}.koli"), src.to_string());
                assert_eq!(code, Some(1), "{src:?}: {err}");
                assert!(err.starts_with("error[E"), "{src:?}: {err}");
            });
        }
    });
}

const RANDOM_PROGRAMS: u64 = 240;

/// Programmi casuali con seme fisso: ogni modalità deve comportarsi come `--no-opt`.
#[test]
fn differential() {
    let sources: Vec<String> = (0..RANDOM_PROGRAMS).map(random::program).collect();
    // Il generatore deve davvero produrre stringhe in tutte le loro forme.
    for (what, mark, least) in [
        ("accodamenti", " = z", 60),
        ("array di stringhe", "var zl", 100),
        ("campi stringa", " = mkt(", 60),
        ("campi stringa riscritti", ".name = cut(", 20),
        ("scelte senza salti", " = 3 * v", 50),
        ("resti per potenze di due", " % 4 == 0 {", 10),
        ("conteggi dei `true`", "var fl", 20),
        ("indici certi", "..len(", 100),
        ("fette accodate", "+ slice(z", 20),
        ("intervalli dei parametri", "guard(", 100),
        ("contatori", " = 5\n", 20),
        ("array per elementi", " = [", 60),
        ("for in", "for e", 80),
        ("operatori composti", " += ", 80),
        ("caratteri", "'a'", 30),
        ("print con più valori", "print(\"m\", ", 20),
        ("split", "split(", 30),
        ("pezzi di `fields` in un ciclo", " in fields(", 8),
        ("`fields` in una variabile", "let lf", 8),
        ("sort", "sort(mut ", 20),
        ("swap", "swap(mut ", 20),
        ("index_of", "index_of(", 20),
        ("parse che può mancare", "!= none", 20),
        ("griglie", "var gd", 150),
        ("struct con array", " = B(vals: ", 150),
        ("prestiti", "let bw", 50),
        ("cessioni", "let tm", 40),
        ("cessioni prima di `break`", "var bk", 30),
        ("righe che crescono", "push(mut gd", 60),
        ("`par for` sulle righe", "push(mut row", 30),
        ("`mut` su una struct", "= mm(mut ", 60),
        ("ricorsione con `mut`", "(mut mm", 40),
        ("più di quattro valori `mut`", "= mfive(mut ", 30),
        ("`mut` su elementi scalari", "mflip(mut mf", 30),
        ("`mut` su un posto in memoria", "mg(mut mm", 40),
        ("alias quasi vietati", "push(mut ma", 40),
        ("accodamenti su posti", ".s += mf", 20),
        ("funzioni matematiche", "sqrt(to_f64(", 20),
        ("`match` su un `enum` in un ciclo", "match ex", 20),
        ("nomi ceduti da un `match`", "match pop(mut el", 20),
        ("`match` come valore", "= match es", 20),
        ("casi senza campi", "kn(ee", 20),
        ("`for i, x in`", "for li", 40),
        ("funzioni sui testi", "= trim(", 20),
        ("parametri `own`", "own_push(", 20),
        ("`if let`", "if let mt", 15),
        ("`T!` con `else err`", "else err {", 40),
        ("`try` a metà di un letterale", "rlit(", 20),
        ("`else` su un valore che manca", ") else ", 40),
        ("forme di velocità", "let sz", 120),
        ("indici nascosti in un ciclo", "% 8 + 8) % 8] += 1", 120),
        ("`mut` sull'indice del ciclo", "mn(mut gn", 120),
    ] {
        let n = sources.iter().filter(|s| s.contains(mark)).count();
        assert!(n >= least, "{what}: solo {n} programmi");
    }
    let files: Vec<PathBuf> = sources
        .iter()
        .enumerate()
        .map(|(seed, src)| temp(&format!("random{seed}.koli"), src))
        .collect();
    let (passed, trapped) = (AtomicUsize::new(0), AtomicUsize::new(0));
    let vectorized = AtomicUsize::new(0);
    parallel(files, |f| {
        let observe = |mode: &[&str]| {
            let o = run(f, &["run", "--stats"], mode);
            (o.status.code(), text(&o.stdout), text(&o.stderr))
        };
        let plain = |mode: &[&str]| {
            let (code, out, err) = observe(mode);
            (code, out, without_simd(&err))
        };
        let want = plain(&["--no-opt"]);
        match want.0 {
            Some(0) if want.2.contains(" live=0") => passed.fetch_add(1, Ordering::Relaxed),
            Some(101) => trapped.fetch_add(1, Ordering::Relaxed),
            code => return Err(format!("uscita {code:?}: {}", want.2)),
        };
        // La modalità normale usa tutti i thread disponibili. Ogni processo costa:
        // qui bastano questi confronti, le combinazioni complete sono nei test `ok` e `trap`.
        // Deve anche entrare davvero nel ciclo vettoriale.
        let normal = observe(&[]);
        if normal.2.contains(" simd=") && !normal.2.contains(" simd=0") {
            vectorized.fetch_add(1, Ordering::Relaxed);
        }
        let normal = (normal.0, normal.1, without_simd(&normal.2));
        if (normal.0, &normal.1) != (want.0, &want.1) || !agrees(&normal.2, &want.2) {
            return Err(format!("normale: {normal:?} diverso da {want:?}"));
        }
        let modes: [&[&str]; 2] = [&["--check-memory", "--threads", "2"], &["--threads", "1"]];
        for mode in modes {
            let got = plain(mode);
            // La verifica della memoria non riscrive i pezzi: può allocare di più,
            // mai più di `--no-opt`.
            let same = if mode.contains(&"--check-memory") {
                (got.0, &got.1) == (normal.0, &normal.1)
                    && agrees(&normal.2, &got.2)
                    && agrees(&got.2, &want.2)
            } else {
                got == normal
            };
            if !same {
                return Err(format!("{mode:?}: {got:?} diverso da {normal:?}"));
            }
        }
        Ok(())
    });
    let (passed, trapped) = (passed.into_inner(), trapped.into_inner());
    println!("programmi casuali: {RANDOM_PROGRAMS}, completati {passed}, in trap {trapped}");
    assert!(
        passed >= 100 && trapped >= 50,
        "{passed} completati, {trapped} in trap"
    );
    let vectorized = vectorized.into_inner();
    println!("nel ciclo vettoriale: {vectorized}");
    assert!(
        second_engine() || vectorized >= 50,
        "solo {vectorized} programmi vettorizzati"
    );
}

/// La corsa tra thread non deve cambiare quale trap si vede.
#[test]
fn trap_is_deterministic() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/trap");
    for name in ["par_low_wins", "par_nested_trap"] {
        let f = dir.join(format!("{name}.koli"));
        let want = text(&koli(&["run", "--threads", "1"], &f).stderr);
        for threads in ["2", "12"] {
            for _ in 0..8 {
                let o = koli(&["run", "--threads", threads], &f);
                assert_eq!(o.status.code(), Some(101), "{name}");
                assert_eq!(text(&o.stderr), want, "{name} con {threads} thread");
            }
        }
    }
}

/// E0510 mostra il percorso fino a `print`.
#[test]
fn print_path() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/err");
    for (name, path) in [
        ("par_print_call", "show → print"),
        ("par_print_cycle", "f → g → print"),
    ] {
        let o = koli(&["check", "--json"], &dir.join(format!("{name}.koli")));
        let out = text(&o.stdout);
        assert!(out.contains(path), "{name}: {out}");
    }
}

/// Il massimo di thread ammesso, con il pool davvero creato.
#[test]
fn most_threads() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let o = koli(
        &["run", "--stats", "--threads", "256"],
        &root.join("bench/koli/matmul_par.koli"),
    );
    assert_eq!(o.status.code(), Some(0), "{}", text(&o.stderr));
    assert_eq!(text(&o.stdout), "687564297\n");
    assert!(text(&o.stderr).contains(" live=0 "));
    let f = root.join("tests/trap/par_low_wins.koli");
    let o = koli(&["run", "--threads", "256"], &f);
    assert_eq!(o.status.code(), Some(101), "{}", text(&o.stderr));
    assert_eq!(
        text(&o.stderr),
        text(&koli(&["run", "--threads", "1"], &f).stderr)
    );
}

/// Trap con blocchi che non terminano mai: si esce con 101 entro 5 secondi.
#[test]
fn trap_with_endless_block() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/trap");
    for name in ["par_endless", "par_endless_alloc", "par_endless_three"] {
        let f = dir.join(format!("{name}.koli"));
        let want = text(&koli(&["run", "--threads", "1"], &f).stderr);
        for threads in ["2", "12"] {
            for _ in 0..5 {
                let mut command = Command::new(env!("CARGO_BIN_EXE_koli"));
                command.args(["run", "--threads", threads]).arg(&f);
                let o = deadline(command, Duration::from_secs(5), name);
                assert_eq!(o.status.code(), Some(101), "{name} con {threads} thread");
                assert_eq!(text(&o.stderr), want, "{name} con {threads} thread");
            }
        }
    }
}

const BIG_FUNCTIONS: u64 = 320;

/// Molte funzioni, alcune oltre il limite di inlining, con chiamate in avanti,
/// ricorsione e `par for`: le rilocazioni attraversano i thread di compilazione.
fn big_program(trap: bool) -> String {
    let mut src = String::new();
    for k in 0..BIG_FUNCTIONS {
        let next = (k + 1) % BIG_FUNCTIONS;
        let far = (k * 7 + 3) % BIG_FUNCTIONS;
        let body = if k % 3 == 0 {
            // Grande: non viene integrata.
            let steps: String = (0..8)
                .map(|j| format!("    s = (s * {} + {j}) % 100003\n", j + 2))
                .collect();
            format!("    var s = x\n{steps}    return s\n")
        } else if k % 3 == 1 {
            format!("    return (x % 1000) * {k} + 1\n")
        } else {
            format!(
                "    var a = array(4, x % 100)\n    par for i in 0..4, r in mut a by 1 {{\n        r[0] = r[0] + i + {k}\n    }}\n    return a[0] + a[3]\n"
            )
        };
        src += &format!(
            "fn fun{k}(x: i64, depth: i64) -> i64 {{\n    if depth > 0 {{\n        return fun{next}(x + 1, depth - 1) + fun{far}(x, 0)\n    }}\n    return g{k}(x)\n}}\nfn g{k}(x: i64) -> i64 {{\n{body}}}\n"
        );
    }
    src += "fn main() {\n    var total = 0\n";
    for k in 0..BIG_FUNCTIONS {
        src += &format!("    total = total + fun{k}({k}, 3)\n    print(total)\n");
        if trap && k == 250 {
            src += "    let a = array(3, total)\n    print(fun250(a[total % 1000 + 3], 1))\n";
        }
    }
    src + "}\n"
}

/// Il risultato non dipende da quanti thread compilano.
#[test]
fn parallel_compilation() {
    // I due programmi, e le modalità di ciascuno, girano insieme.
    std::thread::scope(|s| {
        for (name, trap, code) in [("big.koli", false, 0), ("big_trap.koli", true, 101)] {
            s.spawn(move || {
                let f = temp(name, &big_program(trap));
                let observe = |mode: &[&str]| {
                    let o = run(&f, &["run", "--stats"], mode);
                    (o.status.code(), text(&o.stdout), text(&o.stderr))
                };
                let observe = &observe;
                let modes: [&[&str]; 4] = [&["--threads", "1"], &[], &[], &["--no-opt"]];
                let got: Vec<_> = std::thread::scope(|t| {
                    let running: Vec<_> = modes
                        .iter()
                        .map(|&mode| t.spawn(move || observe(mode)))
                        .collect();
                    running
                        .into_iter()
                        .map(|r| r.join().expect("modalità"))
                        .collect()
                });
                let want = &got[0];
                assert_eq!(want.0, Some(code), "{}", want.2);
                assert!(trap || want.2.contains(" live=0 "), "{}", want.2);
                for (mode, got) in modes.iter().zip(&got).skip(1) {
                    assert_eq!(got, want, "{name} {mode:?}");
                }
            });
        }
    });
}

/// `particles` è il programma di M4a: tutte le modalità finiscono bene.
#[test]
fn particles() {
    let f = Path::new(env!("CARGO_MANIFEST_DIR")).join("bench/koli/particles.koli");
    for mode in [&[][..], &["--no-opt"], &["--check-memory"]] {
        let o = run(&f, &["run", "--stats"], mode);
        assert_eq!(o.status.code(), Some(0), "{}", text(&o.stderr));
        assert_eq!(text(&o.stdout), "278281315\n", "{mode:?}");
        assert!(text(&o.stderr).contains(" live=0 "), "{mode:?}");
    }
}

/// Esegue un programma dato come testo, con lo standard input e le opzioni date.
fn program(name: &str, src: &str, input: &[u8], mode: &[&str]) -> Output {
    let f = temp(name, src);
    let mut command = Command::new(env!("CARGO_BIN_EXE_koli"));
    command.args(["run", "--stats"]).args(mode).arg(&f);
    let o = deadline_with_input(command, Some(input), limit(), name);
    assert_eq!(o.status.code(), Some(0), "{name}: {}", text(&o.stderr));
    o
}

const MODES: [&[&str]; 3] = [&[], &["--no-opt"], &["--check-memory"]];

/// `read_input` legge tutto, byte per byte, e la seconda volta è vuota.
#[test]
fn read_input() {
    let src = "fn main() {\n    let a = read_input()\n    let b = read_input()\n    print(len(a))\n    print(len(b))\n    print(a)\n}\n";
    let inputs: [&[u8]; 4] = [b"", b"ciao\n", b"a\r\nb\0c", b"\xff\xfe\x80 z"];
    for input in inputs {
        for mode in MODES {
            let o = program("input.koli", src, input, mode);
            let mut want = format!("{}\n0\n", input.len()).into_bytes();
            want.extend_from_slice(input);
            want.push(b'\n');
            assert_eq!(o.stdout, want, "{input:?} {mode:?}");
            assert!(text(&o.stderr).contains(" live=0 "));
        }
    }
    // Una riga spezzata a metà di un carattere esce così com'è.
    let src = "fn main() {\n    print(slice(\"è\", 0, 1))\n}\n";
    assert_eq!(program("half.koli", src, b"", &[]).stdout, b"\xc3\n");
}

/// Quante allocazioni: una per una concatenazione, poche per un accodamento ripetuto.
#[test]
fn string_allocations() {
    let allocs = |name: &str, body: &str, mode: &[&str]| {
        let src = format!("fn main() {{\n{body}\n}}\n");
        let err = text(&program(name, &src, b"", mode).stderr);
        assert!(err.contains(" live=0 "), "{err}");
        let n = err.strip_prefix("stats allocs=").expect("statistiche");
        n.split(' ')
            .next()
            .and_then(|n| n.parse::<u64>().ok())
            .expect("numero")
    };
    for mode in MODES {
        assert_eq!(allocs("lit.koli", "let a = \"abc\"\nprint(a)", mode), 0);
        let one = "let x = \"abcdefgh\" + \"ijklmno\" + \"p\"\nprint(x)";
        assert_eq!(allocs("one.koli", one, mode), 1, "{mode:?}");
        // Fino a 15 byte la stringa sta nel valore.
        let short = "var s = \"ab\" + \"cd\"\ns = s + \"efghijklmno\"\nprint(s + slice(s, 0, 0))\nprint(to_str(123456789012345))";
        assert_eq!(allocs("short.koli", short, mode), 0, "{mode:?}");
        // Sul posto (`s` fra gli operandi) finché c'è capacità, poi un blocco nuovo:
        // uno per il primo accodamento e uno per lo sconfinamento.
        // Con `s` due volte il totale supera sempre il doppio: un blocco a ogni giro.
        for (twice, want) in [
            ("s = s + s\ns = s + s\ns = s + s", 5),
            ("s = s + \"-\" + s\ns = s + \"+\" + s", 4),
        ] {
            let body =
                format!("var s = \"abcdefghijklmno\" + \"p\"\ns = s + \"q\"\n{twice}\nprint(s)");
            assert_eq!(allocs("self.koli", &body, mode), want, "{twice} {mode:?}");
        }
        // Una stringa corta che cresce oltre i 15 byte ha un blocco suo.
        let grown = "var s = slice(\"abc\", 1, 2)\ns = s + \"!234567890123456\"\nprint(s)\nprint(slice(\"abc\", 1, 2))";
        assert_eq!(allocs("grown.koli", grown, mode), 1, "{mode:?}");
        let out = program(
            "grown.koli",
            &format!("fn main() {{\n{grown}\n}}\n"),
            b"",
            mode,
        );
        assert_eq!(text(&out.stdout), "b!234567890123456\nb\n", "{mode:?}");
        let big = "var s = \"\"\nfor i in 0..10_000_000 {\ns = s + \"a\"\n}\nprint(len(s))";
        let n = allocs("append.koli", big, mode);
        assert!(n < 100, "{n} allocazioni, {mode:?}");
        // `+=` accoda sul posto come la forma lunga, anche una fetta.
        let compound = "var s = \"\"\nfor i in 0..100_000 {\ns += \"a\"\ns += slice(s, i, i + 1)\n}\nprint(len(s))";
        let n = allocs("compound.koli", compound, mode);
        assert!(n < 100, "{n} allocazioni, {mode:?}");
    }
}

/// `for x in split/fields` riscrive il blocco del pezzo se nessuno l'ha tenuto.
#[test]
fn pieces_reuse_the_block() {
    let src = "fn main() {
    var s = \"\"
    for i in 0..1000 {
        s += \"a-piece-longer-than-fifteen-bytes-\" + to_str(i % 10) + \" \"
    }
    var keep: [str] = []
    var n = 0
    for x in split(s, \" \") {
        n += len(x)
    }
    for i, x in fields(s) {
        if i % 100 == 0 { push(mut keep, x) }
        n += len(x)
    }
    print(n, \" \", len(keep), \" \", keep[0], \" \", keep[9])
}
";
    let mut allocs = Vec::new();
    for mode in MODES {
        let o = program("reuse.koli", src, b"", mode);
        let want =
            "70000 10 a-piece-longer-than-fifteen-bytes-0 a-piece-longer-than-fifteen-bytes-0\n";
        assert_eq!(text(&o.stdout), want, "{mode:?}");
        let (n, rest) = split_allocs(text(&o.stderr).trim());
        assert!(rest.contains(" live=0"), "{mode:?}: {rest}");
        allocs.push(n);
    }
    let [fast, slow, checked] = allocs[..] else {
        unreachable!("tre modalità")
    };
    assert!(fast < 100 && slow > 2000, "{fast} e {slow} allocazioni");
    assert!(checked <= slow, "{checked} e {slow} allocazioni");
}

/// Un pezzo corto conservato non si tiene il blocco di quello enorme di prima.
#[test]
fn kept_pieces_stay_small() {
    let src = "fn main() {
    var big = \"x\"
    for i in 0..18 { big = big + big }
    let s = big + \"\\na short line that is kept\"
    var keep: [str] = []
    for r in 0..100 {
        for x in split(s, \"\\n\") {
            if len(x) < 100 { push(mut keep, x) }
        }
    }
    print(len(keep), \" \", keep[99])
}
";
    let o = program("kept.koli", src, b"", MODES[0]);
    assert_eq!(text(&o.stdout), "100 a short line that is kept\n");
    // Ogni giro alloca lo stato, il pezzo enorme e quello corto, che non è un riuso.
    let (n, _) = split_allocs(text(&o.stderr).trim());
    assert!(n >= 300, "{n} allocazioni");
}

/// Il ciclo percorre il testo com'era all'inizio, anche se il corpo lo allunga.
#[test]
fn walking_a_text_that_grows() {
    let src = "fn main() {
    var s = \"1234567 1234567\"
    s += \"8\"
    for x in fields(s) { s += \"!\" + x }
    for x in split(s, \"!\") { s += \" \" + x }
    print(s)
}
";
    for mode in MODES {
        let o = program("grows.koli", src, b"", mode);
        let want = "1234567 12345678!1234567!12345678 1234567 12345678 1234567 12345678\n";
        assert_eq!(text(&o.stdout), want, "{mode:?}");
        assert!(text(&o.stderr).contains(" live=0"), "{mode:?}");
    }
}

/// `words` è il programma di M4b: stesso risultato in tutte le modalità.
#[test]
fn words() {
    let f = Path::new(env!("CARGO_MANIFEST_DIR")).join("bench/koli/words.koli");
    for mode in [
        &[][..],
        &["--no-opt"],
        &["--check-memory"],
        &["--threads", "1"],
    ] {
        let o = run(&f, &["run", "--stats"], mode);
        assert_eq!(o.status.code(), Some(0), "{}", text(&o.stderr));
        assert_eq!(text(&o.stdout), "84 26771134\n", "{mode:?}");
        // Le parole, tutte di al più 15 byte, non allocano.
        let allocs: u64 = text(&o.stderr)
            .split("allocs=")
            .nth(1)
            .and_then(|s| s.split(' ').next()?.parse().ok())
            .expect("statistiche");
        assert!(allocs < 200_000, "{allocs} allocazioni");
        assert!(text(&o.stderr).contains(" live=0 "), "{mode:?}");
    }
}

/// Un ciclo di `simd_rules`: dichiarazioni, intestazione del `for` e scrittura.
struct Loop {
    write: &'static str,
    /// Vero se il ciclo è ammesso ed entra in quello vettoriale.
    vector: bool,
}

/// Esegue `src` e ritorna (codice di uscita, standard output, standard error
/// senza `simd=N`, `N`).
fn simd_run(name: &str, src: &str, mode: &[&str]) -> (Option<i32>, String, String, u64) {
    let o = run(&temp(name, src), &["run", "--stats"], mode);
    let err = text(&o.stderr);
    let simd = err
        .split(" simd=")
        .nth(1)
        .and_then(|s| s.trim().parse().ok())
        .unwrap_or(0);
    (o.status.code(), text(&o.stdout), without_simd(&err), simd)
}

/// Il programma dà con e senza ottimizzazione lo stesso risultato; `N` di `simd=N`.
/// Dopo un trap non c'è la riga delle statistiche, e `N` vale 0 qualunque cosa sia
/// successo: per quei casi conta solo il confronto con il codice di uscita e il trap.
fn simd_same(name: &str, src: &str) -> (Option<i32>, u64) {
    let fast = simd_run(name, src, &[]);
    let slow = simd_run(name, src, &["--no-opt"]);
    let checked = simd_run(name, src, &["--check-memory"]);
    assert_eq!(slow.3, 0, "{name}: `--no-opt` non vettorizza\n{src}");
    for other in [&fast, &checked] {
        assert_eq!(
            (&other.0, &other.1, &other.2),
            (&slow.0, &slow.1, &slow.2),
            "{name}\n{src}"
        );
    }
    (fast.0, fast.3)
}

/// Quattro array di 16 elementi con valori diversi, alcuni interi e una struct.
const SIMD_SETUP: &str = "struct P { x: f64 }
fn fill(a: mut [f64], s: f64) {
    for i in 0..len(a) {
        a[i] = to_f64(i) * s + 1.0 / (to_f64(i) + 3.0)
    }
}
fn main() {
    var a = array(16, 0.0)
    var b = array(16, 0.0)
    var c = array(16, 0.0)
    var d = array(16, 0)
    var ps = array(16, P(x: 1.0))
    fill(mut a, 0.1)
    fill(mut b, -0.7)
    fill(mut c, 3.3)
    let k = 1.5
    let base = 2
    let two = 2
    let p = P(x: 2.0)
";

const SIMD_DUMP: &str = "
    for i in 0..16 {
        print(a[i])
        print(b[i])
        print(c[i])
        print(ps[i].x)
    }
}
";

/// Per ogni regola della sezione 2 di `docs/m5.md` un caso ammesso e uno escluso.
#[test]
fn simd_rules() {
    let yes = |write| Loop {
        write,
        vector: true,
    };
    let no = |write| Loop {
        write,
        vector: false,
    };
    let loops = [
        // L'indice: `j`, `base + j` con `j` ultimo, `j + x`.
        yes("a[j] = b[j]"),
        yes("a[base + j] = b[j]"),
        yes("a[base * two + j] = b[j + base]"),
        yes("a[base - two + base + j] = b[j]"),
        yes("a[(base - two) * 3 + j] = c[base + 1 + j]"),
        yes("a[j + two] = b[j]"),
        yes("a[j + (base - two)] = b[j + base * two]"),
        no("a[j + base + 1] = b[j]"),
        no("a[j - 1 + 1] = b[j]"),
        no("a[j * 1] = b[j]"),
        no("a[two + j + 0] = b[j]"),
        no("a[base + j] = b[j + j]"),
        no("a[d[0] + j] = b[j]"),
        no("a[len(d) - 16 + j] = b[j]"),
        no("a[base / 2 + j] = b[j]"),
        // L'espressione.
        yes("a[j] = 2.0"),
        yes("a[j] = k"),
        yes("a[j] = -b[j]"),
        yes("a[j] = (b[j] + c[j]) * k - b[j] / c[j] + 0.25"),
        yes("a[j] = -(k - b[j]) * -1.0"),
        no("a[j] = p.x"),
        no("a[j] = b[j] + p.x"),
        no("a[j] = ps[j].x"),
        no("a[j] = to_f64(d[j])"),
        no("a[j] = to_f64(j)"),
        no("a[j] = b[d[0]]"),
        no("a[j] = b[0]"),
        no("a[j] = twice(b[j])"),
        // La scrittura: un elemento `f64` di un array, uno solo.
        no("ps[j].x = b[j]"),
        no("d[j] = d[j] + 1"),
        no("a[j] = b[j]\n        c[j] = b[j]"),
        no("if j > 0 {\n            a[j] = b[j]\n        }"),
        no("let t = b[j]\n        a[j] = t"),
        // Letture dall'array scritto: solo allo stesso indice.
        yes("a[j] = a[j] * a[j] + b[j]"),
        yes("a[base + j] = a[base + j] + b[j]"),
        // La forma con `+=` e simili è ammessa come quella lunga.
        yes("a[j] += b[j]"),
        yes("a[base * two + j] *= k"),
        yes("a[j + two] -= b[j] / c[j]"),
        no("a[d[0] + j] += b[j]"),
        no("a[base + j] = a[j] + b[j]"),
        no("a[j] = a[j + 1]"),
        no("a[j + 1] = a[j] + b[j]"),
        // Un altro indice dello stesso array è ammesso se a tempo di esecuzione
        // la zona è la stessa (`base == two`) o separata.
        yes("a[base + j] = a[two + j] + b[j]"),
        yes("a[j] = a[j + 8] + b[j]"),
        no("a[j] = a[j + 7] + b[j]"),
        no("a[j + 7] = a[j] * 2.0"),
    ];
    // Un thread per caso: ognuno avvia tre processi.
    let check = |n: usize, l: &Loop| {
        let src = format!(
            "fn twice(x: f64) -> f64 {{\n    return x * 2.0\n}}\n{SIMD_SETUP}    for j in 0..8 {{\n        {}\n    }}{SIMD_DUMP}",
            l.write
        );
        let (code, simd) = simd_same(&format!("simd_rule{n}.koli"), &src);
        assert_eq!(code, Some(0), "{}", l.write);
        assert_eq!(simd, simd_count(u64::from(l.vector)), "{}", l.write);
    };
    std::thread::scope(|s| {
        for (n, l) in loops.iter().enumerate() {
            let check = &check;
            s.spawn(move || check(n, l));
        }
    });
}

/// Lunghezze, basi ai limiti, accessi che escono di un solo elemento.
#[test]
fn simd_limits() {
    let program = |body: &str| format!("{SIMD_SETUP}{body}{SIMD_DUMP}");
    // I casi si raccolgono e poi si eseguono in parallelo: (nome, sorgente, atteso).
    let mut cases: Vec<(String, String, (Option<i32>, u64))> = Vec::new();
    let mut case = |name: &str, src: String, want| cases.push((name.to_string(), src, want));
    // Da 0 a 9 giri: sotto 4 resta il ciclo normale.
    for giri in 0..10 {
        let src = program(&format!(
            "    for j in 3..{} {{\n        a[j] = b[j] * k\n    }}",
            3 + giri
        ));
        let want = (Some(0), u64::from(giri >= 4));
        case(&format!("simd_len{giri}.koli"), src, want);
    }
    // Basi negative con `lo` che le compensa.
    let src = program("    let m = -5\n    for j in 5..13 {\n        a[m + j] = b[j + m]\n    }");
    case("simd_negative.koli", src, (Some(0), 1));
    // Intervallo vuoto o invertito, anche agli estremi di `i64`.
    let src = program(
        "    for j in 9223372036854775807..-9223372036854775808 {\n        a[j] = k\n    }",
    );
    case("simd_reversed.koli", src, (Some(0), 0));
    // Un solo elemento fuori, alla fine e all'inizio, per ogni resto da 0 a 3.
    for rest in 0..4 {
        let giri = 8 + rest;
        for (n, write) in ["a[base + j] = b[j]", "c[j] = a[base + j]"]
            .iter()
            .enumerate()
        {
            let inside = program(&format!(
                "    let from = 14 - {giri}\n    for j in from..14 {{\n        {write}\n    }}"
            ));
            let name = format!("simd_edge{n}_{rest}.koli");
            case(&name, inside, (Some(0), 1));
            let beyond = program(&format!(
                "    let from = 15 - {giri}\n    for j in from..15 {{\n        {write}\n    }}"
            ));
            let name = format!("simd_beyond{n}_{rest}.koli");
            case(&name, beyond, (Some(101), 0));
        }
        for (n, write) in ["a[j - 0 + j] = b[j]", "a[m + j] = b[j]", "c[j] = a[j + m]"]
            .iter()
            .enumerate()
            .skip(1)
        {
            let before = program(&format!(
                "    let m = -1\n    for j in 0..{giri} {{\n        {write}\n    }}"
            ));
            let name = format!("simd_before{n}_{rest}.koli");
            case(&name, before, (Some(101), 0));
        }
    }
    // Base che va in overflow: nel prodotto, nella somma con `lo` e con `hi`.
    for (n, (setup, write, range)) in [
        (
            "let big = 4611686018427387904",
            "a[big * 4 + j] = b[j]",
            "0..8",
        ),
        (
            "let big = 9223372036854775807",
            "a[big + 1 + j] = b[j]",
            "0..8",
        ),
        ("let big = 9223372036854775807", "a[big + j] = b[j]", "1..9"),
        ("let big = 9223372036854775800", "a[big + j] = b[j]", "0..8"),
        ("let big = 9223372036854775807", "a[j + big] = b[j]", "1..9"),
        (
            "let big = -9223372036854775807",
            "a[big - 2 + j] = b[j]",
            "0..8",
        ),
    ]
    .iter()
    .enumerate()
    {
        let src = program(&format!(
            "    {setup}\n    for j in {range} {{\n        {write}\n    }}"
        ));
        let name = format!("simd_overflow{n}.koli");
        case(&name, src, (Some(101), 0));
    }
    // Il trap avviene dopo le stesse iterazioni anche con un valore che ne ha uno.
    let src =
        program("    var zero = 0\n    for j in 0..8 {\n        a[1 / zero + j] = b[j]\n    }");
    case("simd_divide.koli", src, (Some(101), 0));
    let next = AtomicUsize::new(0);
    std::thread::scope(|s| {
        for _ in 0..std::thread::available_parallelism().map_or(4, |n| n.get()) {
            s.spawn(|| {
                while let Some((name, src, want)) = cases.get(next.fetch_add(1, Ordering::Relaxed))
                {
                    let want = (want.0, simd_count(want.1));
                    assert_eq!(simd_same(name, src), want, "{name}");
                }
            });
        }
    });
}

/// Valori speciali, `par for` e funzioni integrate.
#[test]
fn simd_values() {
    let src = "fn scale(out: mut [f64], a: [f64], k: f64) {
    for j in 0..len(a) {
        out[j] = a[j] * k
    }
}
fn main() {
    var a = array(8, 0.0)
    a[1] = -0.0
    a[2] = 1.0 / 0.0
    a[3] = -1.0 / 0.0
    a[4] = 0.0 / 0.0
    a[5] = 5e
    var b = array(8, 0.0)
    scale(mut b, a, -1.0)
    for j in 0..8 {
        print(b[j])
    }
    for j in 0..8 {
        b[j] = -a[j]
    }
    for j in 0..8 {
        print(b[j])
    }
    for j in 0..8 {
        b[j] = a[j] / a[j] - a[j]
    }
    for j in 0..8 {
        print(b[j])
    }
    var grid = array(64, 0.0)
    par for i in 0..8, row in mut grid by 8 {
        for j in 0..8 {
            row[j] = row[j] + a[j] * to_f64(i)
        }
        let x = to_f64(i)
        for j in 0..len(row) {
            row[j] = row[j] * x + a[j]
        }
    }
    for j in 0..64 {
        print(grid[j])
    }
}
"
    .replace("a[5] = 5e", "a[5] = 0.1");
    // `scale`, due cicli in `main` e, in ognuno degli 8 giri del `par for`, il
    // secondo: il primo ha una conversione.
    assert_eq!(
        simd_same("simd_values.koli", &src),
        (Some(0), simd_count(11))
    );
    for threads in ["1", "2", "12"] {
        let got = simd_run("simd_values.koli", &src, &["--threads", threads]);
        assert_eq!(
            (got.0, got.3),
            (Some(0), simd_count(11)),
            "{threads} thread"
        );
    }
}

/// Stringhe a cavallo fra le due parole (7, 8) e fra valore e blocco (15, 16), con byte 0
/// e 255 presi dallo standard input, per ogni operazione.
#[test]
fn short_strings() {
    const LENS: [usize; 8] = [0, 1, 7, 8, 14, 15, 16, 17];
    let input: &[u8] = b"\x00\xff234567\x00\xffabcdef\x00\xff";
    let src = "struct W {
    s: str,
    n: i64,
}
fn check(all: str, n: i64, m: i64) {
    let s = slice(all, 0, n)
    let t = slice(all, 0, m)
    let cat = slice(all, 0, n / 2) + slice(all, n / 2, n)
    var grown = \"\"
    for i in 0..n {
        grown = grown + slice(all, i, i + 1)
    }
    var sliced = slice(all, 0, n / 3)
    sliced = sliced + slice(all, n / 3, n)
    print(s)
    print(len(s))
    print(s == cat)
    print(s != grown)
    print(s == sliced)
    print(s == t)
    print(s != t)
    print(s < t)
    print(s <= t)
    print(s > t)
    print(s >= t)
    print(s == all)
    for i in 0..len(s) {
        print(s[i])
    }
    var a = array(2, s)
    a[1] = a[1] + t
    var w = W(s: s, n: m)
    w.s = w.s + t
    var ws = array(2, w)
    print(a[0] == s)
    print(a[1])
    print(len(ws[1].s))
    print(ws[1].s == a[1])
    let first = ws[0].s
    print(first[0 * ws[0].n] + len(a[0]))
}
fn main() {
    let all = read_input()
    let lens = array(8, 0)
    var ls = copy(lens)
    ls[1] = 1
    ls[2] = 7
    ls[3] = 8
    ls[4] = 14
    ls[5] = 15
    ls[6] = 16
    ls[7] = 17
    for i in 0..8 {
        for j in 0..8 {
            if ls[i] > 0 {
                check(all, ls[i], ls[j])
            }
        }
    }
    var parts = array(64, \"\")
    par for i in 0..8, row in mut parts by 8 {
        for j in 0..8 {
            var p = slice(all, 0, ls[i])
            p = p + slice(all, 0, ls[j])
            row[j] = p
        }
    }
    for i in 0..len(parts) {
        print(parts[i])
    }
}
";
    let mut want = Vec::new();
    let mut line = |bytes: &[u8]| {
        want.extend_from_slice(bytes);
        want.push(b'\n');
    };
    for n in LENS {
        for m in LENS {
            if n == 0 {
                continue;
            }
            let (s, t) = (&input[..n], &input[..m]);
            line(s);
            line(n.to_string().as_bytes());
            for b in [
                true,
                false,
                true,
                s == t,
                s != t,
                s < t,
                s <= t,
                s > t,
                s >= t,
                s == input,
            ] {
                line(b.to_string().as_bytes());
            }
            for &b in s {
                line(b.to_string().as_bytes());
            }
            let joined = [s, t].concat();
            line(b"true");
            line(&joined);
            line((n + m).to_string().as_bytes());
            line(b"true");
            line((usize::from(s[0]) + n).to_string().as_bytes());
        }
    }
    for n in LENS {
        for m in LENS {
            line(&[&input[..n], &input[..m]].concat());
        }
    }
    let mut modes = MODES.to_vec();
    modes.push(&["--threads", "1"]);
    modes.push(&["--threads", "3", "--check-memory"]);
    for mode in modes {
        let o = program("short_strings.koli", src, input, mode);
        assert!(o.stdout == want, "{mode:?}: {:?}", text(&o.stdout));
        assert!(text(&o.stderr).contains(" live=0 "), "{mode:?}");
    }
}

/// I programmi con dati annidati scritti da un modello (`bench/ai/m7`), così come
/// sono.
#[test]
fn nested_programs() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("bench/ai/m7/koli");
    let six = "3: the fox the dog and\n4: over lazy\n5: quick brown jumps again again\n";
    for (name, want) in [
        ("n01", "0\n135\n"),
        ("n02", "200\n6\n"),
        ("n03", "21\n4\nroot a c d e b\n"),
        ("n04", "5\n"),
        ("n05", "95\n1006\n"),
        ("n06", six),
        ("n07", "184\n"),
        ("n08", "3.25\n1.5\n"),
    ] {
        let f = dir.join(format!("{name}.koli"));
        for mode in MODES {
            let o = run(&f, &["run", "--stats"], mode);
            assert_eq!(o.status.code(), Some(0), "{name}: {}", text(&o.stderr));
            assert_eq!(text(&o.stdout), want, "{name} {mode:?}");
            assert!(text(&o.stderr).contains(" live=0 "), "{name} {mode:?}");
        }
    }
    // L'esercizio della consegna 1 di M7b.
    let f = dir.join("../../m7b/koli/e06.koli");
    for mode in MODES {
        let o = run(&f, &["run", "--stats"], mode);
        assert_eq!(o.status.code(), Some(0), "e06: {}", text(&o.stderr));
        assert_eq!(text(&o.stdout), "2 3 2\nverde\n", "e06 {mode:?}");
        assert!(text(&o.stderr).contains(" live=0 "), "e06 {mode:?}");
    }
}

/// Accodare a un campo, a un elemento o a un parametro `mut` non copia la
/// stringa a ogni giro: i blocchi allocati crescono con il logaritmo dei giri.
#[test]
fn appends_to_places_in_place() {
    let src = r#"
struct P { text: str }
fn add(s: mut str) {
    s += "cd"
}
fn main() {
    var p = P(text: "")
    var rows = ["", ""]
    var whole = ""
    for i in 0..20000 {
        p.text += "ab"
        rows[i % 2] = rows[i % 2] + "x"
        add(mut whole)
    }
    print(len(p.text), " ", len(rows[0]), " ", len(whole))
}
"#;
    for mode in MODES {
        let o = program("append_places.koli", src, b"", mode);
        assert_eq!(text(&o.stdout), "40000 10000 40000\n", "{mode:?}");
        let (allocs, stats) = split_allocs(text(&o.stderr).trim());
        assert!(allocs < 100, "{mode:?}: {allocs} blocchi");
        assert!(stats.contains(" live=0"), "{mode:?}: {stats}");
    }
}

/// Ciò che il solo codice del primo errore non dice: quanti errori, e se il
/// consiglio è di quelli che risolvono.
#[test]
fn diagnostics_that_can_be_followed() {
    let check = |name: &str, src: &str| {
        let o = koli(&["check"], &temp(name, src));
        assert_eq!(o.status.code(), Some(1), "{name}");
        text(&o.stderr)
    };
    // Dopo E0302 il nome vale per la variabile nuova: nessun errore a cascata.
    let taken = check(
        "taken.koli",
        "fn total() -> i64 {\n    return 1\n}\nfn main() {\n    var total = 0\n    total += 5\n    print(total)\n    let n = 3\n    print(n)\n    let n = \"abc\"\n    print(n + \"d\")\n}\n",
    );
    assert_eq!(taken.matches("error[").count(), 2, "{taken}");
    assert_eq!(taken.matches("error[E0302]").count(), 2, "{taken}");
    // Per un parametro e una variabile di ciclo si propone un nome nuovo.
    let fixed = check(
        "fixed.koli",
        "fn f(x: i64) {\n    x = 1\n    for i in 0..3 {\n        i = 2\n    }\n}\nfn main() {\n}\n",
    );
    for help in ["`var x2 = x`", "`var i2 = i`"] {
        assert!(fixed.contains(help), "{fixed}");
    }
    // I rami mancanti di E0701 si possono incollare: un campo che si chiama come
    // qualcosa di visibile riceve un nome libero.
    let missing = check(
        "missing.koli",
        "enum E {\n    a,\n    b(print: i64, n: i64),\n}\nfn main() {\n    let n = 1\n    match E.a {\n        a => print(n)\n    }\n}\n",
    );
    assert!(missing.contains("b(print2, n2) => ..."), "{missing}");
    // Un nome di ramo non si ridichiara: l'aiuto ne propone uno nuovo.
    let arm = check(
        "arm.koli",
        "enum E {\n    a(n: i64, v: [i64]),\n}\nfn main() {\n    match E.a(1, [2]) {\n        a(n, v) => {\n            n = 2\n            push(mut v, 3)\n        }\n    }\n}\n",
    );
    for help in ["`var n2 = n`", "`var v2 = copy(v)`"] {
        assert!(arm.contains(help), "{arm}");
    }
    // `push` su un prestito: copiarlo o modificare la radice, non `var b`.
    let lent = check(
        "lent.koli",
        "fn main() {\n    var g = [[1]]\n    let b = g[0]\n    push(mut b, 5)\n}\n",
    );
    assert!(
        lent.contains("error[E0507]") && lent.contains("`var x = copy(b)`, or change `g`"),
        "{lent}"
    );
    // `var` su un posto è un errore solo: modificare il nome non ne aggiunge un altro.
    for (form, rest) in [
        ("if var e = b.a {\n push(mut e, 1)\n }", ""),
        ("while var e = b.a {\n push(mut e, 1)\n break\n }", ""),
        ("var e = b.a else {\n return\n }", "push(mut e, 1)"),
    ] {
        let src = format!(
            "struct Box {{\n a: [i64]?,\n}}\nfn f(b: mut Box) {{\n {form}\n {rest}\n}}\nfn main() {{\n}}\n"
        );
        let once = check("place.koli", &src);
        assert_eq!(once.matches("error[").count(), 1, "{once}");
        assert!(once.contains("error[E0515]"), "{once}");
    }
}

/// L'accodamento sul posto non sposta il trap: resta sulla lettura a destra.
#[test]
fn append_keeps_the_trap_position() {
    let src = "fn main() {\n    var rows = [\"a\"]\n    rows[9] = rows[9] + \"x\"\n}\n";
    for mode in MODES {
        let o = run(&temp("append_trap.koli", src), &["run"], mode);
        let err = text(&o.stderr);
        assert!(err.contains(":3:15: "), "{mode:?}: {err}");
    }
}

/// LLVM calcola in un colpo cicli che altrimenti durerebbero anni: l'overflow di un
/// contatore, che lì diventa raggiungibile, deve restare un trap. Con Cranelift
/// il programma non finirebbe, quindi si prova solo il secondo motore.
#[test]
fn counter_overflow_second_engine() {
    if !second_engine() {
        return;
    }
    let endless = temp(
        "contatore.koli",
        "fn main() {\nvar c = 0\nfor i in 0..1152921504606846976 {\nc = c + 16\n}\nprint(c)\n}\n",
    );
    let o = run(&endless, &["run"], &[]);
    assert_eq!(o.status.code(), Some(101));
    assert!(
        text(&o.stderr).starts_with("trap[T01]"),
        "{}",
        text(&o.stderr)
    );
}

/// Un errore che arriva in fondo a `main` si scrive su stderr, dopo ciò che il
/// programma aveva già stampato, ed esce con 1.
#[test]
fn an_error_from_main() {
    let cases = [
        (
            "fn f() -> i64! {\n    fail \"non trovato\"\n}\nfn main() {\n    print(\"prima\")\n    let x = try f()\n    print(x)\n}\n",
            "error: non trovato\n",
        ),
        (
            "fn main() {\n    let why = \"direttamente, con un testo lungo\"\n    print(\"prima\")\n    fail why\n}\n",
            "error: direttamente, con un testo lungo\n",
        ),
    ];
    for (src, want) in cases {
        for mode in MODES {
            let o = run(&temp("main_fails.koli", src), &["run"], mode);
            assert_eq!(o.status.code(), Some(1), "{mode:?}");
            assert_eq!(text(&o.stdout), "prima\n", "{mode:?}");
            assert_eq!(text(&o.stderr), want, "{mode:?}");
        }
    }
}

/// Programmi intorno ai valori in cui un controllo si può togliere: stesso
/// risultato o stesso trap, codice, riga e colonna.
fn on_the_edge(name: &str, program: fn(u64) -> String) {
    let count = std::env::var("KOLI_BOUNDS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(3000u64);
    let files: Vec<PathBuf> = (0..count)
        .map(|seed| temp(&format!("{name}{seed}.koli"), &program(seed)))
        .collect();
    let (passed, trapped) = (AtomicUsize::new(0), AtomicUsize::new(0));
    parallel(files, |f| {
        let observe = |mode: &[&str]| {
            let o = run(f, &["run", "--threads", "2"], mode);
            (o.status.code(), text(&o.stdout), text(&o.stderr))
        };
        let want = observe(&["--no-opt"]);
        match want.0 {
            Some(0) => passed.fetch_add(1, Ordering::Relaxed),
            Some(101) => trapped.fetch_add(1, Ordering::Relaxed),
            code => return Err(format!("uscita {code:?}: {}", want.2)),
        };
        let got = observe(&[]);
        if got != want {
            return Err(format!("{got:?} diverso da {want:?}"));
        }
        Ok(())
    });
    let (passed, trapped) = (passed.into_inner(), trapped.into_inner());
    println!("{name}: programmi {count}, completati {passed}, in trap {trapped}");
    assert!(passed * 5 >= count as usize && trapped * 8 >= count as usize);
}

/// Potenze di due, dove la versione veloce dei cicli toglie i controlli.
#[test]
fn bounds_differential() {
    on_the_edge("bounds", bounds::program);
}

/// Intervalli di tutto il programma e controlli raggruppati.
#[test]
fn ranges_differential() {
    on_the_edge("ranges", ranges::program);
}

/// Vero se `run --llvm` trova LLVM.
fn llvm_engine() -> bool {
    let probe = temp("sonda_llvm.koli", "fn main() {\n}\n");
    koli(&["run", "--llvm"], &probe).status.success()
}

/// Ogni programma di `files` stampa ciò che dice il suo `.out` sui due motori; con
/// un `.err` accanto deve invece finire in trap con quel messaggio.
fn on_both_engines(files: Vec<PathBuf>) {
    let mut engines: Vec<&[&str]> = vec![&["run"]];
    if llvm_engine() {
        engines.push(&["run", "--llvm"]);
    }
    parallel(files, |f| {
        let want = std::fs::read_to_string(f.with_extension("out")).map_err(|e| e.to_string())?;
        let failure = std::fs::read_to_string(f.with_extension("err")).ok();
        for engine in &engines {
            let o = koli(engine, f);
            let (out, err) = (text(&o.stdout), text(&o.stderr));
            let code = if failure.is_some() { 101 } else { 0 };
            let bad_err = failure
                .as_ref()
                .is_some_and(|w| !err.contains(w.trim_end()));
            if o.status.code() != Some(code) || out != want.replace("\r\n", "\n") || bad_err {
                return Err(format!("{engine:?}: {:?}\n{out}{err}", o.status.code()));
            }
        }
        Ok(())
    });
}

/// Ricorsioni ad albero, che con LLVM hanno una convenzione di chiamata loro: più
/// argomenti dei registri, decimali, ritorni di due valori, chiamate da un ciclo con
/// altri valori vivi, e un overflow in fondo.
#[test]
fn tree_recursion() {
    let source = r#"fn many(n: i64, a: i64, b: f64, c: bool, d: i64, e: i64, f: i64, g: f64, h: i64, i: i64, j: i64, k: i64, l: i64, m: i64) -> i64 {
    if n <= 0 {
        if c {
            return a + d * 2 + e * 3 + f * 5 + h * 7 + i * 11 + j * 13 + k * 17 + l * 19 + m * 23 + to_i64(b * 4.0 - g)
        }
        return a - m
    }
    let x = many(n - 1, a + 1, b + 0.5, not c, e, d, h, g * 1.5, f, j, i, l, k, m + 1)
    let y = many(n - 2, a - 1, g, c, d + n, e, f, b, h, i, k, j, l, m)
    return x - y + a * n
}

fn text(n: i64, k: i64) -> str {
    if n == 0 {
        return "."
    }
    return text(n - 1, k) + to_str(k) + text(n - 1, k + 1)
}

fn real(n: i64, x: f64) -> f64 {
    if n == 0 {
        return x
    }
    return real(n - 1, x * 0.5) + real(n - 1, x * 0.25 + 1.0)
}

fn main() {
    var s = 0
    var r = 1.25
    for i in 0..12 {
        s = s * 3 % 1000003 + many(i, i, 0.75, i % 2 == 0, 1, 2, 3, 0.5, 4, 5, 6, 7, 8, 9)
        r = r * 0.5 + real(i % 7, to_f64(i))
    }
    print(s)
    print(r)
    print(text(4, 1))
    print(many(3, 9223372036854775800, 1.0, true, 1, 2, 3, 0.5, 4, 5, 6, 7, 8, 9))
}
"#;
    let f = temp("albero.koli", source);
    let out = "791778\n26.62420654296875\n.1.1.2.1.2.2.3.1.2.2.3.2.3.3.4.\n";
    std::fs::write(f.with_extension("out"), out).expect("scrittura");
    let err = "albero.koli:4:30: integer overflow";
    std::fs::write(f.with_extension("err"), err).expect("scrittura");
    on_both_engines(vec![f]);
}

#[test]
fn modules() {
    on_both_engines(files("modules"));
}

/// Le librerie incluse, con i loro vettori di prova.
#[test]
fn libraries() {
    if Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/lib")
        .is_dir()
    {
        on_both_engines(files("lib"));
    }
}

/// Scrive i file in una cartella nuova e ne ritorna il primo.
fn project(name: &str, files: &[(&str, &str)]) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("cartella");
    for (file, content) in files {
        std::fs::write(dir.join(file), content).expect("scrittura");
    }
    dir.join(files[0].0)
}

#[test]
fn module_errors() {
    const MAIN: &str = "fn main() {\n}\n";
    let used = |first: &str| format!("{first}\nfn main() {{\n}}\n");
    type Case<'a> = (&'a str, Vec<(&'a str, String)>, &'a str);
    let cases: &[Case] = &[
        (
            "mancante",
            vec![("a.koli", used("use \"b.koli\""))],
            "error[E0902] a.koli:1:1: cannot read",
        ),
        (
            "altro_file",
            vec![
                ("a.koli", used("use \"segreto.txt\"")),
                ("segreto.txt", "password\n".into()),
            ],
            "error[E0902] a.koli:1:1: the file of a `use` ends in `.koli`",
        ),
        (
            "libreria",
            vec![("a.koli", used("use nothing"))],
            "error[E0902] a.koli:1:1: unknown library `nothing`\nhelp: included libraries: ",
        ),
        (
            "dopo",
            vec![("a.koli", format!("{MAIN}use text\n"))],
            "error[E0201] a.koli:3:1:",
        ),
        (
            "stesso_alias",
            vec![
                ("a.koli", used("use \"b.koli\"\nuse \"c.koli\"")),
                ("b.koli", "fn f() {\n}\n".into()),
                ("c.koli", "use \"d/b.koli\"\n".into()),
                ("d/b.koli", "fn g() {\n}\n".into()),
            ],
            "error[E0901] c.koli:1:1:",
        ),
        (
            "nome_preso",
            vec![
                ("a.koli", used("use \"b.koli\"\nfn b() {\n}")),
                ("b.koli", String::new()),
            ],
            "error[E0302] a.koli:2:4:",
        ),
        (
            "nome_riservato",
            vec![
                ("a.koli", used("use \"for.koli\"")),
                ("for.koli", String::new()),
            ],
            "error[E0302] a.koli:1:1: `for` cannot be the name of a module",
        ),
        (
            "nome_non_valido",
            vec![
                ("a.koli", used("use \"my-b.koli\"")),
                ("my-b.koli", String::new()),
            ],
            "error[E0302] a.koli:1:1: `my-b` cannot be the name of a module",
        ),
        (
            "builtin_nel_modulo",
            vec![
                ("a.koli", used("use \"b.koli\"")),
                ("b.koli", "fn len() {\n}\n".into()),
            ],
            "error[E0302] b.koli:1:4: the name `len` is already in use",
        ),
        (
            "nome_inesistente",
            vec![
                (
                    "a.koli",
                    "use \"b.koli\"\nfn main() {\n    b.foo()\n}\n".into(),
                ),
                ("b.koli", String::new()),
            ],
            "error[E0301] a.koli:3:5: unknown name `b.foo`",
        ),
        (
            "nome_del_principale",
            vec![
                (
                    "a.koli",
                    "use \"b.koli\"\nfn own() {\n}\nfn main() {\n    b.f()\n}\n".into(),
                ),
                ("b.koli", "fn f() {\n    own()\n}\n".into()),
            ],
            "error[E0301] b.koli:2:5: unknown name `b.own`",
        ),
        (
            "errore_nel_modulo",
            vec![
                (
                    "a.koli",
                    "use \"b.koli\"\nfn main() {\n    b.f()\n}\n".into(),
                ),
                (
                    "b.koli",
                    "\u{feff}fn f() {\n    let a = [1]\n    let c = a\n    print(a[0], c[0])\n}\n"
                        .into(),
                ),
            ],
            "error[E0514] b.koli:4:11: `a` was moved at line 3:",
        ),
        (
            "tipo_extern",
            vec![(
                "a.koli",
                used("extern \"x\" {\n    fn f(a: [bool])\n}"),
            )],
            "error[E0903] a.koli:2:10:",
        ),
        (
            "ritorno_extern",
            vec![(
                "a.koli",
                used("extern \"x\" {\n    fn f() -> [bool]!\n}"),
            )],
            "error[E0903] a.koli:2:8:",
        ),
        (
            "nome_libreria",
            vec![("a.koli", used("extern \"../x\" {\n    fn f()\n}"))],
            "error[E0903] a.koli:1:8:",
        ),
        (
            "koli_riservato",
            vec![("a.koli", used("extern \"koli\" {\n    fn f()\n}"))],
            "error[E0903] a.koli:1:8:",
        ),
        (
            "due_librerie",
            vec![
                ("a.koli", used("use \"d/b.koli\"\nextern \"x\" {\n    fn f()\n}")),
                ("d/b.koli", "extern \"X\" {\n    fn f()\n}\n".into()),
            ],
            "error[E0905] d/b.koli:1:8:",
        ),
        (
            "extern_in_par",
            vec![(
                "a.koli",
                "extern \"x\" {\n    fn f(a: i64)\n}\nfn main() {\n    var a = [0]\n    par for i in 0..1, r in mut a by 1 {\n        f(i)\n    }\n}\n"
                    .into(),
            )],
            "error[E0510] a.koli:7:9: `extern function` is not allowed in a `par for`",
        ),
    ];
    for (name, files, want) in cases {
        let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("mod_{name}"));
        std::fs::create_dir_all(dir.join("d")).expect("cartella");
        for (file, content) in files {
            std::fs::write(dir.join(file), content).expect("scrittura");
        }
        let o = Command::new(env!("CARGO_BIN_EXE_koli"))
            .current_dir(&dir)
            .args(["check", "a.koli"])
            .output()
            .expect("koli");
        let err = text(&o.stderr);
        assert_eq!(o.status.code(), Some(1), "{name}: {err}");
        assert!(err.starts_with(want), "{name}: {err}");
    }
}

#[test]
fn check_a_library_and_json() {
    let lib = project(
        "solo_libreria",
        &[("l.koli", "fn f() -> i64 {\n    return 1\n}\n")],
    );
    assert_eq!(koli(&["check", "--lib"], &lib).status.code(), Some(0));
    assert_eq!(koli(&["check"], &lib).status.code(), Some(1));
    // Con `--lib` si controlla anche ciò che nessuno chiama.
    let main = project(
        "json_moduli",
        &[
            ("a.koli", "use \"b.koli\"\nfn main() {\n}\n"),
            ("b.koli", "fn f() -> i64 {\n    return true\n}\n"),
        ],
    );
    assert_eq!(koli(&["check"], &main).status.code(), Some(0));
    let o = koli(&["check", "--lib", "--json"], &main);
    let line = object(text(&o.stdout).trim()).expect("JSON");
    assert_eq!(get(&line, "line"), Some(&Json::Num(2)), "{line:?}");
    let shown = text(&o.stdout);
    assert_eq!(shown.matches("\"file\":").count(), 1, "{shown}");
    assert!(shown.contains("/b.koli\""), "{shown}");
    // Con più file da controllare la chiave resta una sola.
    let both = koli(
        &["check", "--lib", "--json", main.to_str().expect("UTF-8")],
        &main,
    );
    for line in text(&both.stdout).lines() {
        assert_eq!(line.matches("\"file\":").count(), 1, "{line}");
    }
}

/// Un sorgente ostile non può scrivere nel terminale di chi fa `koli check`: i
/// caratteri di controllo citati nelle diagnostiche escono come testo.
#[test]
fn diagnostics_hide_control_characters() {
    let sources = [
        "fn f(g: [[str]]) -> [str] {\n return g[len(\"\x1b]0;x\x07\")]\n}\nfn main() {}\n",
        "fn main() {\n f(mut \"\u{9b}2J\")\n}\n",
        "fn main() {\n \x1b\n}\n",
    ];
    for (i, src) in sources.into_iter().enumerate() {
        let o = koli(&["check"], &temp(&format!("control{i}.koli"), src));
        assert_eq!(o.status.code(), Some(1), "caso {i}");
        let err = text(&o.stderr);
        assert!(err.starts_with("error[E"), "{err:?}");
        assert!(
            !err.chars().any(|c| c.is_control() && c != '\n'),
            "caso {i}: {err:?}"
        );
    }
}

/// `koli check` su una lunga catena di prestiti di prestiti non ha un costo cubico.
#[test]
fn long_borrow_chains_are_checked_quickly() {
    let mut src = String::from("fn main() {\nvar g = [[1]]\nlet r0 = g[0]\n");
    for i in 1..6000 {
        src += &format!("let r{i} = r{}\n", i - 1);
    }
    src += "print(len(r5999))\n}\n";
    let o = koli(&["check"], &temp("borrow_chain.koli", &src));
    assert_eq!(o.status.code(), Some(0), "{}", text(&o.stderr));
}

/// `C:nome` non è un percorso relativo al file che lo usa: parte dalla cartella
/// corrente di quell'unità.
#[cfg(windows)]
#[test]
fn use_refuses_a_path_relative_to_a_drive() {
    let file = temp("drive_use.koli", "use \"C:name.koli\"\nfn main() {}\n");
    let o = koli(&["check"], &file);
    let err = text(&o.stderr);
    assert_eq!(o.status.code(), Some(1), "{err}");
    assert!(err.contains("the path of a `use` is relative"), "{err}");
}

/// Anche il nome di un modulo, che viene dal sorgente, esce senza caratteri di
/// controllo.
#[cfg(windows)]
#[test]
fn module_names_hide_control_characters() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("control\u{9b}dir");
    std::fs::create_dir_all(&dir).expect("cartella");
    std::fs::write(dir.join("bad.koli"), "fn f( {\n").expect("modulo");
    let file = temp(
        "control_module.koli",
        "use \"control\u{9b}dir/bad.koli\"\nfn main() {}\n",
    );
    let o = koli(&["check"], &file);
    let err = text(&o.stderr);
    assert_eq!(o.status.code(), Some(1), "{err}");
    assert!(!err.chars().any(|c| c.is_control() && c != '\n'), "{err:?}");
}

/// `index_of` in un testo non costa il prodotto delle due lunghezze.
#[test]
fn searching_a_long_text_in_a_longer_one_is_linear() {
    let src = "fn main() {\n\
        var s = \"a\"\n\
        for i in 0..22 { s = s + s }\n\
        let part = s + \"b\"\n\
        for i in 0..2 { s = s + s }\n\
        print(index_of(s, part) else -1)\n\
        print(index_of(s + \"b\", part) else -1)\n\
        }\n";
    let o = koli(&["run"], &temp("long_search.koli", src));
    assert_eq!(text(&o.stdout), "-1\n12582912\n", "{}", text(&o.stderr));
}

/// Chi legge comincia tardi, quindi una scrittura è a metà quando lo stack finisce: ogni
/// riga esce una volta sola.
#[test]
fn a_slow_reader_gets_each_line_once() {
    let source = "fn down(n: i64) -> i64 {\n    if n < 0 { return 0 }\n    \
                  return down(n + 1) + n % 7\n}\nfn main() {\n    \
                  for i in 0..20000 { print(\"row \", i) }\n    \
                  var s = 1\n    for i in 0..3000000 { s = (s * 31 + i) % 1000003 }\n    \
                  if s >= 0 { print(down(1)) }\n}\n";
    let file = project("lento", &[("a.koli", source)]);
    let child = Command::new(env!("CARGO_BIN_EXE_koli"))
        .arg("run")
        .arg(&file)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("avvio");
    std::thread::sleep(Duration::from_secs(2));
    let o = child.wait_with_output().expect("uscita");
    let want: String = (0..20000).map(|i| format!("row {i}\n")).collect();
    assert!(text(&o.stdout) == want, "{} byte", o.stdout.len());
    assert!(!o.status.success());
}

/// Verso una pipe le righe escono a blocchi: nessuna si perde, nell'ordine di sempre, né
/// quando il programma finisce male.
#[test]
fn printed_lines_reach_a_pipe() {
    let mut want = String::new();
    for i in 0..20_000 {
        want += &format!("{i}\nrow {i} of 20000 1.5 true\n");
    }
    // Una riga più lunga del blocco, con righe corte prima e dopo.
    let long = "x".repeat(200_000);
    want += &format!("{long}\nè\n\nlast\n");
    let body = "fn main() {\n    for i in 0..20000 {\n        print(i)\n        \
        print(\"row \", i, \" of \", 20000, \" \", 1.5, \" \", true)\n    }\n    \
        var long = \"\"\n    for i in 0..200000 {\n        long += \"x\"\n    }\n    \
        print(long)\n    print(\"è\")\n    print(\"\")\n    print(\"last\")\n";
    let trap = format!("{body}    var a = [1]\n    print(a[1])\n}}\n");
    let deep = format!(
        "fn down(n: i64) -> i64 {{\n    let a = array(4, n)\n    if n == 0 {{\n        \
         return a[0]\n    }}\n    return down(n - 1) + a[1]\n}}\n{body}    \
         print(down(100000000))\n}}\n"
    );
    let ends = format!("{body}}}\n");
    for (name, source) in [("intere", ends), ("trap", trap), ("profonde", deep)] {
        let file = project(name, &[("a.koli", &source)]);
        for mode in modes(&file) {
            let o = run(&file, &["run"], &mode);
            assert!(
                text(&o.stdout) == want,
                "{name} {mode:?}: {} byte invece di {}: {}",
                o.stdout.len(),
                want.len(),
                text(&o.stderr)
            );
            assert_eq!(o.status.success(), name == "intere", "{name} {mode:?}");
        }
    }
}

/// Una riga esce da sola dopo poco anche se il programma calcola ancora, pure quando la
/// precedente è uscita prima del tempo, per un messaggio su stderr.
#[test]
fn a_line_does_not_wait_for_the_next_one() {
    let source = "use io\n\nfn busy(n: i64) -> i64 {\n    var s = 1\n    \
                  for i in 0..n { s = (s * 31 + i) % 1000003 }\n    return s\n}\nfn main() {\n    \
                  var s = 0\n    for i in 0..50 {\n        print(\"a\")\n        \
                  io.eprint(\"x\")\n        s += busy(3000000)\n    }\n    \
                  print(\"b\")\n    print(s + busy(1000000000000))\n}\n";
    let file = project("subito", &[("a.koli", source)]);
    let mut child = Command::new(env!("CARGO_BIN_EXE_koli"))
        .arg("run")
        .arg(&file)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("avvio");
    let mut out = child.stdout.take().expect("stdout");
    let (tell, told) = std::sync::mpsc::channel();
    let reader = std::thread::spawn(move || {
        let mut lines = [0; 102];
        let read = out.read_exact(&mut lines);
        let _ = tell.send(read.map(|()| lines));
    });
    let found = told.recv_timeout(limit());
    let _ = child.kill();
    let _ = child.wait();
    reader.join().expect("lettore");
    let lines = found.expect("la riga non esce").expect("lettura");
    assert_eq!(text(&lines), "a\n".repeat(50) + "b\n");
}
