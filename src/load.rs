//! Carica il file principale e i file che usa con `use`. Il sorgente diventa
//! uno solo, la concatenazione dei file, e le posizioni restano offset in quello.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use crate::ast::{External, Program};
use crate::check::is_builtin;
use crate::diag::{Diag, LineMap, Span};
use crate::lex::{self, Tok, Token};
use crate::parse::{self, Module};

include!(concat!(env!("OUT_DIR"), "/libs.rs"));

/// Ciò che il caricamento produce, anche quando il programma è sbagliato.
pub struct Source {
    pub lines: LineMap,
    /// Il nome di ogni file e dove inizia, per `LineMap::listed`.
    pub listing: String,
    pub program: Result<Program, Diag>,
    /// Le librerie dinamiche di `extern`: (nome, cartella di chi la dichiara).
    pub libraries: Vec<(String, String)>,
}

/// Un file da analizzare.
struct Unit {
    /// Il posto nel sorgente unico.
    start: usize,
    tokens: Vec<Token>,
    /// Come si mostra il file.
    shown: String,
    /// La cartella con cui si mostrano e si leggono i file che usa; `None` per una
    /// libreria inclusa.
    dir: Option<String>,
    /// Manca per il file principale.
    module: Option<Module>,
    /// I nomi usati qui con `use`, ognuno con il file che indica.
    aliases: HashMap<String, usize>,
}

struct Loader {
    src: String,
    units: Vec<Unit>,
    /// Il file di ogni alias del programma, per chiave: percorso canonico o `koli:nome`.
    loaded: HashMap<String, usize>,
    by_alias: HashMap<String, usize>,
    libraries: Vec<(String, String)>,
}

/// Con `lib` il file principale è una libreria: nessuna funzione si toglie.
pub fn load(file: &str, text: &str, lib: bool) -> Source {
    let mut loader = Loader {
        src: String::new(),
        units: Vec::new(),
        loaded: HashMap::new(),
        by_alias: HashMap::new(),
        libraries: Vec::new(),
    };
    if let Ok(path) = std::fs::canonicalize(file) {
        loader.loaded.insert(path.to_string_lossy().into_owned(), 0);
    }
    let dir = Path::new(file)
        .parent()
        .map_or_else(String::new, |d| d.to_string_lossy().into_owned());
    let program = loader
        .add(file.to_string(), Some(dir), None, text)
        .and_then(|()| loader.all(lib));
    let mut listing = file.to_string();
    for unit in &loader.units[1..] {
        listing += &format!("\0{}\0{}", unit.start, unit.shown);
    }
    Source {
        lines: LineMap::listed(&loader.src, &listing),
        listing,
        program,
        libraries: loader.libraries,
    }
}

impl Loader {
    /// Accoda un file al sorgente unico e ne fa l'analisi lessicale.
    fn add(
        &mut self,
        shown: String,
        dir: Option<String>,
        module: Option<Module>,
        text: &str,
    ) -> Result<(), Diag> {
        if !self.units.is_empty() {
            self.src.push('\n');
        }
        let start = self.src.len();
        // Le posizioni sono in u32.
        if start.saturating_add(text.len()) >= u32::MAX as usize {
            return Err(Diag::new(
                "E0902",
                Span::default(),
                "the program is too large",
            ));
        }
        self.src.push_str(text);
        self.units.push(Unit {
            start,
            tokens: Vec::new(),
            shown,
            dir,
            module,
            aliases: HashMap::new(),
        });
        let moved = |span: Span| Span::new(span.start as usize + start, span.end as usize + start);
        let mut tokens = lex::lex(text).map_err(|mut d| {
            d.span = moved(d.span);
            d
        })?;
        for t in &mut tokens {
            t.span = moved(t.span);
        }
        self.units.last_mut().expect("appena aggiunto").tokens = tokens;
        Ok(())
    }

    /// Carica i file usati, poi analizza tutto e toglie ciò che non serve.
    fn all(&mut self, lib: bool) -> Result<Program, Diag> {
        let mut i = 0;
        while i < self.units.len() {
            for (used, span) in used(&self.units[i].tokens) {
                self.include(i, used, span)?;
            }
            i += 1;
        }
        let names: Vec<HashMap<String, Span>> =
            self.units.iter().map(|u| top_level(&u.tokens)).collect();
        for (unit, own) in self.units.iter_mut().zip(&names) {
            // In ordine di posizione, così l'errore è sempre lo stesso.
            let clash = own
                .iter()
                .filter(|(name, _)| unit.aliases.contains_key(*name))
                .min_by_key(|(_, span)| span.start);
            if let Some((name, &span)) = clash {
                let msg = format!("the name `{name}` is already in use by a `use`");
                return Err(Diag::new("E0302", span, msg));
            }
            if let Some(module) = &mut unit.module {
                module.names = own.keys().cloned().collect();
            }
        }
        let mut program = Program {
            structs: Vec::new(),
            funcs: Vec::new(),
        };
        let mut own = 0;
        for (i, unit) in self.units.iter_mut().enumerate() {
            qualify(&mut unit.tokens, &unit.aliases, &names);
            let first = program.funcs.len();
            parse::parse(&self.src, &unit.tokens, unit.module.as_ref(), &mut program)?;
            for f in &program.funcs[first..] {
                if let Some(x) = &f.external {
                    declare(&mut self.libraries, x, unit.dir.as_deref())?;
                }
            }
            if i == 0 {
                own = program.funcs.len();
            }
        }
        if !lib {
            prune(&mut program, own);
        }
        Ok(program)
    }

    /// `use` scritto in `span` nel file `by`.
    fn include(&mut self, by: usize, used: Used, span: Span) -> Result<(), Diag> {
        let refused = |what: &str| Diag::new("E0902", span, what);
        let missing = |what: String| {
            let libs: Vec<&str> = LIBS.iter().map(|l| l.0).collect();
            let libs = if libs.is_empty() {
                "none".to_string()
            } else {
                libs.join(", ")
            };
            Diag::new("E0902", span, what).help(format!("included libraries: {libs}"))
        };
        let (alias, key, found) = match used {
            Used::Library(name) => {
                let Some(&(_, text)) = LIBS.iter().find(|l| l.0 == name) else {
                    return Err(missing(format!("unknown library `{name}`")));
                };
                let key = format!("koli:{name}");
                (
                    name,
                    key.clone(),
                    Found::Library(format!("{key}.koli"), text),
                )
            }
            Used::File(written) => {
                let Some(dir) = &self.units[by].dir else {
                    return Err(refused("an included library cannot use a file"));
                };
                // `C:nome` non ha la radice, ma parte dalla cartella corrente di `C:`.
                let drive = matches!(
                    Path::new(&written).components().next(),
                    Some(std::path::Component::Prefix(_))
                );
                if Path::new(&written).has_root() || drive || written.contains('\0') {
                    return Err(refused("the path of a `use` is relative"));
                }
                // Così un errore non può citare il contenuto di un altro file.
                if Path::new(&written).extension() != Some("koli".as_ref()) {
                    return Err(refused("the file of a `use` ends in `.koli`"));
                }
                let shown = if dir.is_empty() {
                    written.clone()
                } else {
                    format!("{dir}/{written}")
                };
                let path = std::fs::canonicalize(&shown)
                    .map_err(|e| missing(format!("cannot read `{shown}`: {e}")))?;
                let stem = Path::new(&written)
                    .file_stem()
                    .map_or_else(String::new, |s| s.to_string_lossy().into_owned());
                let name = matches!(
                    lex::lex(&stem).as_deref(),
                    Ok([Token { kind: Tok::Ident(n), .. }, _]) if *n == stem
                );
                if !name || is_builtin(&stem) || stem == "none" {
                    let msg = format!("`{stem}` cannot be the name of a module");
                    return Err(Diag::new("E0302", span, msg).help("rename the file"));
                }
                let key = path.to_string_lossy().into_owned();
                (stem, key, Found::File(shown, path))
            }
        };
        // Un ciclo può tornare al file principale: allora è un modulo anche lui.
        if self.loaded.get(&key) == Some(&0) && !self.by_alias.contains_key(&alias) {
            self.by_alias.insert(alias.clone(), 0);
            self.units[0].module = Some(Module {
                name: alias.clone(),
                names: HashSet::new(),
                root: true,
            });
        }
        let index = match (self.by_alias.get(&alias), self.loaded.get(&key)) {
            (Some(&a), Some(&k)) if a == k => k,
            (None, None) => {
                let index = self.units.len();
                self.loaded.insert(key, index);
                self.by_alias.insert(alias.clone(), index);
                let module = Module {
                    name: alias.clone(),
                    names: HashSet::new(),
                    root: false,
                };
                match found {
                    Found::Library(shown, text) => self.add(shown, None, Some(module), text)?,
                    Found::File(shown, path) => {
                        let text = std::fs::read_to_string(&path)
                            .map_err(|e| missing(format!("cannot read `{shown}`: {e}")))?;
                        let dir = Path::new(&shown)
                            .parent()
                            .map_or_else(String::new, |d| d.to_string_lossy().into_owned());
                        let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
                        self.add(shown, Some(dir), Some(module), text)?;
                    }
                }
                index
            }
            _ => {
                let msg = format!("two different modules are named `{alias}`");
                return Err(Diag::new("E0901", span, msg).help("rename one of the files"));
            }
        };
        self.units[by].aliases.insert(alias, index);
        Ok(())
    }
}

/// Controlla il nome di una libreria di `extern` e ne ricorda la cartella;
/// `dir` manca per una libreria inclusa. Il nome `koli` è il runtime.
fn declare(
    libraries: &mut Vec<(String, String)>,
    x: &External,
    dir: Option<&str>,
) -> Result<(), Diag> {
    let name = x.library.as_str();
    let error = |code, msg: String| Err(Diag::new(code, x.span, msg));
    if name == "koli" {
        // L'ambiente serve ai test: le funzioni native si provano senza librerie.
        if dir.is_some() && std::env::var_os("KOLI_TEST_NATIVE").is_none() {
            return error(
                "E0903",
                "`extern \"koli\"` is only for the included libraries".into(),
            );
        }
        return Ok(());
    }
    let Some(dir) = dir else {
        return error("E0903", "an included library cannot load a file".into());
    };
    let valid = !name.is_empty()
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
    if !valid {
        return error(
            "E0903",
            "the name of a library has only letters, digits, `_` and `-`".into(),
        );
    }
    // I nomi di file di Windows non distinguono le maiuscole.
    match libraries.iter().find(|l| l.0.eq_ignore_ascii_case(name)) {
        Some((n, d)) if n == name && same_folder(d, dir) => Ok(()),
        Some(_) => error(
            "E0905",
            format!("two different libraries are named `{name}`"),
        ),
        None => {
            libraries.push((name.to_string(), dir.to_string()));
            Ok(())
        }
    }
}

fn same_folder(a: &str, b: &str) -> bool {
    let full = |d: &str| std::fs::canonicalize(if d.is_empty() { "." } else { d }).ok();
    a == b || full(a).is_some_and(|a| Some(a) == full(b))
}

enum Used {
    Library(String),
    File(String),
}

enum Found {
    Library(String, &'static str),
    File(String, PathBuf),
}

/// I `use` in testa a un file. Quelli scritti male li segnala il parser.
fn used(tokens: &[Token]) -> Vec<(Used, Span)> {
    let mut out = Vec::new();
    let mut at = 0;
    while let Some(t) = tokens.get(at) {
        match &t.kind {
            Tok::Newline => at += 1,
            Tok::Ident(n) if n == "use" => {
                let Some(what) = tokens.get(at + 1) else {
                    break;
                };
                let span = Span {
                    start: t.span.start,
                    end: what.span.end,
                };
                match &what.kind {
                    Tok::Ident(name) => out.push((Used::Library(name.clone()), span)),
                    Tok::Str(path) => {
                        let path = String::from_utf8_lossy(path).into_owned();
                        out.push((Used::File(path), span));
                    }
                    _ => break,
                }
                at += 2;
            }
            _ => break,
        }
    }
    out
}

/// I nomi di primo livello di un file: `fn`, `struct` ed `enum`, anche i `fn`
/// dentro un `extern`.
fn top_level(tokens: &[Token]) -> HashMap<String, Span> {
    let mut names = HashMap::new();
    let (mut depth, mut external) = (0usize, false);
    for (i, t) in tokens.iter().enumerate() {
        match &t.kind {
            Tok::LBrace => depth += 1,
            Tok::RBrace => {
                depth = depth.saturating_sub(1);
                external &= depth > 0;
            }
            Tok::Ident(n) if depth == 0 && n == "extern" => {
                external = matches!(
                    tokens.get(i + 1),
                    Some(Token {
                        kind: Tok::Str(_),
                        ..
                    })
                );
            }
            Tok::Fn | Tok::Struct | Tok::Enum if depth == 0 || (depth == 1 && external) => {
                if let Some(Token {
                    kind: Tok::Ident(name),
                    span,
                }) = tokens.get(i + 1)
                {
                    names.entry(name.clone()).or_insert(*span);
                }
            }
            _ => {}
        }
    }
    names
}

/// `alias . nome` diventa un solo nome, se il modulo ha `nome` o se segue `(`.
/// Altrimenti resta il campo di una variabile.
fn qualify(
    tokens: &mut Vec<Token>,
    aliases: &HashMap<String, usize>,
    names: &[HashMap<String, Span>],
) {
    if aliases.is_empty() {
        return;
    }
    let mut out: Vec<Token> = Vec::with_capacity(tokens.len());
    let mut i = 0;
    while i < tokens.len() {
        let t = &tokens[i];
        let joined = match (&t.kind, tokens.get(i + 1), tokens.get(i + 2)) {
            (
                Tok::Ident(alias),
                Some(Token { kind: Tok::Dot, .. }),
                Some(Token {
                    kind: Tok::Ident(name),
                    span,
                }),
            ) if !matches!(out.last(), Some(Token { kind: Tok::Dot, .. })) => aliases
                .get(alias)
                .filter(|&&target| {
                    names[target].contains_key(name)
                        || matches!(
                            tokens.get(i + 3),
                            Some(Token {
                                kind: Tok::LParen,
                                ..
                            })
                        )
                })
                .map(|_| Token {
                    kind: Tok::Ident(format!("{alias}.{name}")),
                    span: Span {
                        start: t.span.start,
                        end: span.end,
                    },
                }),
            _ => None,
        };
        match joined {
            Some(joined) => {
                out.push(joined);
                i += 3;
            }
            None => {
                out.push(t.clone());
                i += 1;
            }
        }
    }
    *tokens = out;
}

/// Toglie le funzioni dei moduli, dopo le prime `own`, che il file principale
/// non raggiunge: così una libreria grande non costa.
fn prune(program: &mut Program, own: usize) {
    if own == program.funcs.len() {
        return;
    }
    let index: HashMap<&str, usize> = program
        .funcs
        .iter()
        .enumerate()
        .map(|(i, f)| (f.name.name.as_str(), i))
        .collect();
    let mut keep = vec![false; program.funcs.len()];
    let mut todo: Vec<usize> = (0..own).collect();
    keep[..own].fill(true);
    while let Some(f) = todo.pop() {
        for name in &program.funcs[f].calls {
            if let Some(&g) = index.get(name.as_str()) {
                if !keep[g] {
                    keep[g] = true;
                    todo.push(g);
                }
            }
        }
    }
    // Di due con lo stesso nome vanno tenute entrambe: l'errore è del checker.
    let kept: HashSet<String> = (0..keep.len())
        .filter(|&i| keep[i])
        .map(|i| program.funcs[i].name.name.clone())
        .collect();
    program.funcs.retain(|f| kept.contains(&f.name.name));
}
