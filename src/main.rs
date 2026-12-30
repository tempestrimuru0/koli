mod aot;
mod ast;
mod builtins;
mod check;
mod codegen;
mod crates;
mod diag;
mod elfexe;
mod float;
mod foreign;
mod hardware;
mod heap;
mod image;
mod lex;
mod llvm;
mod load;
mod native;
mod pages;
mod par;
mod parse;
mod pe;
mod runtime;
mod shared;
mod sort;
mod strings;
mod tast;

use std::io::Write;
use std::process::ExitCode;
use std::time::Instant;

use diag::{Diag, LineMap};
use shared::STACK;

#[cfg(windows)]
const USAGE: &str =
    "usage: koli check [--json] [--lib] FILE...\n       koli run [--time] [--stats] [--no-opt] [--threads N] [--llvm] FILE [-- ARG...]\n       koli build [--fast] FILE -o PROGRAM.exe";
#[cfg(not(windows))]
const USAGE: &str =
    "usage: koli check [--json] [--lib] FILE...\n       koli run [--time] [--stats] [--no-opt] [--threads N] [--llvm] FILE [-- ARG...]\n       koli build [--fast] FILE -o PROGRAM";

struct Options {
    run: bool,
    json: bool,
    /// `check --lib`: il file è una libreria, senza `main`.
    lib: bool,
    time: bool,
    stats: bool,
    opt: bool,
    threads: Option<usize>,
    file: String,
    /// Gli argomenti del programma eseguito, dopo `--`.
    args: Vec<String>,
    /// Gli altri file di `check`, controllati nello stesso processo.
    others: Vec<String>,
    /// `run` su più file che non devono compilare: di ognuno stampa gli errori,
    /// senza eseguire niente. Per i test.
    refuse: bool,
    /// Il file da creare: c'è solo con `build`.
    output: Option<String>,
    /// `build` non scrive: `file` elenca dei sorgenti, e di ognuno stampa l'impronta
    /// dell'eseguibile. Per i test.
    digest: bool,
    /// `build --fast`: senza LLVM.
    fast: bool,
    /// Il secondo motore di `run`.
    llvm: bool,
    /// Prefisso dei file di LLVM da scrivere, per leggere il codice.
    emit: Option<std::path::PathBuf>,
}

fn options() -> Option<Options> {
    let mut args = std::env::args().skip(1);
    let (run, build) = match args.next()?.as_str() {
        "run" => (true, false),
        "check" => (false, false),
        "build" => (false, true),
        _ => return None,
    };
    let mut o = Options {
        run,
        json: false,
        lib: false,
        time: false,
        stats: false,
        opt: true,
        threads: None,
        file: String::new(),
        args: Vec::new(),
        others: Vec::new(),
        refuse: false,
        output: None,
        digest: false,
        fast: false,
        // Per passare tutta la suite dal secondo motore senza cambiare i test.
        llvm: std::env::var("KOLI_ENGINE").is_ok_and(|v| v == "llvm"),
        emit: None,
    };
    while let Some(a) = args.next() {
        match a.as_str() {
            "--json" if !run && !build => o.json = true,
            "--lib" if !run && !build => o.lib = true,
            "-o" if build && o.output.is_none() => o.output = Some(args.next()?),
            // Opzione interna per i test: non compare nell'uso.
            "--digest" if build => o.digest = true,
            // Opzione interna per i test: non compare nell'uso.
            "--refuse" if run => o.refuse = true,
            "--fast" if build => o.fast = true,
            "--llvm" if run => o.llvm = true,
            // Opzione interna, per capire il codice.
            "--llvm-emit" if run || build => o.emit = Some(args.next()?.into()),
            "--time" if run => o.time = true,
            "--stats" if run => o.stats = true,
            // Opzione interna per i test: non compare nell'uso.
            "--check-memory" if run => runtime::set_check_memory(),
            "--no-opt" if run => o.opt = false,
            "--threads" if run => {
                let n = args.next()?.parse().ok()?;
                if !(1..=par::MAX_THREADS).contains(&n) {
                    return None;
                }
                o.threads = Some(n);
            }
            "--" if run => o.args = args.by_ref().collect(),
            _ if a.starts_with('-') => return None,
            _ if o.file.is_empty() => o.file = a,
            _ => o.others.push(a),
        }
    }
    // Più file solo dove non si esegue né si scrive niente.
    let many = !o.others.is_empty();
    if many && (build || (run && !o.refuse)) {
        return None;
    }
    let target = o.output.is_some() != o.digest;
    (!o.file.is_empty() && target == build).then_some(o)
}

/// Il programma controllato, con il sorgente unico di tutti i suoi file.
struct Frontend {
    lines: LineMap,
    listing: String,
    program: Result<check::TProgram, Vec<Diag>>,
    /// (nome, cartella) delle librerie dinamiche dichiarate.
    libraries: Vec<(String, String)>,
}

fn frontend(file: &str, src: &str, lib: bool) -> Frontend {
    let loaded = load::load(file, src, lib);
    let program = loaded
        .program
        .map_err(|d| vec![d])
        .and_then(|p| check::check(&p, &loaded.lines, lib));
    Frontend {
        lines: loaded.lines,
        listing: loaded.listing,
        program,
        libraries: loaded.libraries,
    }
}

/// `build --digest`: una riga per ogni sorgente elencato in `list`, uno per riga.
fn digests(list: &str, fast: bool) -> u8 {
    let engine = engine(fast).ok();
    for file in list.lines() {
        let digest = std::fs::read_to_string(file)
            .map_err(|e| e.to_string())
            .and_then(|src| {
                let front = frontend(file, &src, false);
                let program = front.program.map_err(|_| "does not compile".to_string())?;
                let src = front.lines.source();
                aot::executable(&program, &front.listing, src, engine.as_ref(), None)
            })
            .map(|bytes| aot::digest(&bytes));
        match digest {
            Ok(d) => println!("{d:016x} {file}"),
            Err(e) => {
                eprintln!("koli: {file}: {e}");
                return 1;
            }
        }
    }
    0
}

/// Il secondo motore per `koli build`, o perché si usa Cranelift.
fn engine(fast: bool) -> Result<llvm::Exe, String> {
    if fast {
        return Err("--fast".into());
    }
    llvm::for_exe()
}

/// `koli build`: codice d'uscita 1 per un errore nel programma, 2 per il file di uscita.
fn build(o: &Options, out: &str, program: &check::TProgram, listing: &str, src: &str) -> u8 {
    let engine = engine(o.fast);
    match &engine {
        Ok(_) => eprintln!("koli: code generated with LLVM"),
        Err(why) => eprintln!("koli: code generated with Cranelift ({why})"),
    }
    let written = aot::executable(program, listing, src, engine.as_ref().ok(), o.emit.clone())
        .map_err(|e| (1, e))
        .and_then(|bytes| aot::write(out, &bytes).map_err(|e| (2, e)));
    match written {
        Ok(()) => 0,
        Err((code, e)) => {
            eprintln!("koli: {e}");
            code
        }
    }
}

/// Una diagnosi come riga JSON. Con più file ogni riga dice di quale parla; di un
/// modulo lo dice già.
fn json_line(
    o: &Options,
    file: &str,
    d: &diag::Diag,
    lines: &LineMap,
    out: &mut impl Write,
) -> std::io::Result<()> {
    let json = d.json(lines);
    if o.others.is_empty() || lines.file(d.span.start).is_some() {
        writeln!(out, "{json}")
    } else {
        writeln!(out, "{{\"file\":{},{}", diag::json_str(file), &json[1..])
    }
}

fn execute(o: &Options, file: &str, src: &str) -> u8 {
    if o.digest {
        return digests(src, o.fast);
    }
    let start = Instant::now();
    let front = frontend(file, src, o.lib);
    let lines = front.lines;
    let program = match front.program {
        Ok(p) => p,
        Err(errors) => {
            let mut out = std::io::stdout().lock();
            for d in &errors {
                let _ = if !o.json {
                    writeln!(std::io::stderr(), "{}", d.text(file, &lines))
                } else {
                    json_line(o, file, d, &lines, &mut out)
                };
            }
            return 1;
        }
    };
    // Si costruiscono solo le librerie di cui si chiama qualcosa; `check` nessuna.
    let mut libraries = front.libraries;
    let called = program.called_libraries();
    libraries.retain(|l| called.contains(l.0.as_str()));
    let libraries = if o.output.is_none() && !o.run {
        Vec::new()
    } else {
        match crates::prepare(&libraries) {
            Ok(l) => l,
            Err(e) => {
                eprintln!("koli: {e}");
                return 1;
            }
        }
    };
    if let Some(out) = &o.output {
        if let Err(e) = crates::check_copy(&libraries, out) {
            eprintln!("koli: {e}");
            return 2;
        }
        let code = build(o, out, &program, &front.listing, lines.source());
        if code != 0 {
            return code;
        }
        return match crates::copy(&libraries, out) {
            Ok(()) => 0,
            Err(e) => {
                eprintln!("koli: {e}");
                2
            }
        };
    }
    if o.refuse {
        eprintln!("koli: {file}: compiles, but an error was expected");
        return 0;
    }
    if !o.run {
        return 0;
    }
    let frontend_us = start.elapsed().as_micros();
    if o.stats {
        runtime::set_counting();
    }
    runtime::set_source(&front.listing, lines.source());
    runtime::set_args(o.args.clone());
    foreign::set_libraries(libraries);
    runtime::crash::watch();
    par::configure(o.threads, STACK);
    let start = Instant::now();
    let run: Box<dyn FnOnce()> = if o.llvm {
        let options = llvm::Options {
            opt: o.opt,
            cpu: "x86-64".into(),
            emit: o.emit.clone(),
        };
        match llvm::compile(&program, &options) {
            Ok(jit) => Box::new(|| jit.run()),
            Err(e) => {
                eprintln!("koli: {e}");
                return 1;
            }
        }
    } else {
        let jit = codegen::compile(&program, o.opt, o.stats, o.threads == Some(1));
        Box::new(|| jit.run())
    };
    let codegen_us = start.elapsed().as_micros();
    let before = llvm::cycles();
    let start = Instant::now();
    run();
    runtime::flush();
    let run_us = start.elapsed().as_micros();
    let run_cycles = llvm::cycles() - before;
    if o.time {
        eprintln!("time frontend_us={frontend_us} codegen_us={codegen_us} run_us={run_us} run_cycles={run_cycles}");
    }
    if o.stats {
        let (allocs, live) = runtime::stats();
        let simd = runtime::simd_entries();
        eprintln!("stats allocs={allocs} live={live} simd={simd}");
    }
    0
}

fn main() -> ExitCode {
    let Some(o) = options() else {
        eprintln!("{USAGE}");
        return ExitCode::from(2);
    };
    if let Some(out) = &o.output {
        if let Err(e) = aot::check_output(&o.file, out) {
            eprintln!("koli: {e}");
            return ExitCode::from(2);
        }
    }
    // Con più file, il codice d'uscita è il peggiore.
    let code = std::iter::once(&o.file)
        .chain(&o.others)
        .map(|file| {
            let code = one(&o, file);
            if o.refuse {
                // Il test vuole l'esito di ognuno, non solo il peggiore.
                eprintln!("exit {code} {file}");
            }
            code
        })
        .max();
    ExitCode::from(code.unwrap_or(0))
}

/// Legge un file e lo tratta in un thread suo.
fn one(o: &Options, file: &str) -> u8 {
    let read = match std::fs::read_to_string(file) {
        // Le posizioni sono in u32.
        Ok(s) if s.len() < u32::MAX as usize => Ok(s),
        Ok(_) => Err("file too large".to_string()),
        Err(e) => Err(e.to_string()),
    };
    let src = match read {
        Ok(s) => s,
        Err(e) if o.json => {
            // Chi legge le righe JSON non deve cercare questo errore altrove.
            let msg = format!("cannot read `{file}`: {e}");
            let d = diag::Diag::new("E0902", diag::Span::default(), msg);
            let _ = json_line(o, file, &d, &LineMap::new(""), &mut std::io::stdout());
            return 2;
        }
        Err(e) => {
            eprintln!("koli: {file}: {e}");
            return 2;
        }
    };
    let src = src.strip_prefix('\u{feff}').unwrap_or(&src);
    let code = std::thread::scope(|s| {
        let worker = std::thread::Builder::new()
            .stack_size(STACK)
            .spawn_scoped(s, || execute(o, file, src));
        worker.map(std::thread::ScopedJoinHandle::join)
    });
    // Un panic nel compilatore (per esempio un limite di Cranelift) è un errore, non un crash.
    match code {
        Ok(Ok(code)) => code,
        _ => {
            eprintln!("koli: internal compiler error");
            1
        }
    }
}
