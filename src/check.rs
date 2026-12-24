//! Nomi, tipi, regole di memoria e di flusso. Produce l'albero tipizzato.
//! Qui le regole che si decidono istruzione per istruzione; quelle che seguono
//! il flusso (E0506, E0513, E0514) sono in `memory`.

use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};

use crate::ast::*;
use crate::diag::{Diag, LineMap, Span};
use crate::native;
pub use crate::tast::*;
use matches::Yield;
pub use optional::Wrap;
use optional::{is_none, Taken};

#[path = "effects.rs"]
mod effects;
#[path = "matches.rs"]
mod matches;
#[path = "memory.rs"]
mod memory;
#[path = "optional.rs"]
mod optional;

/// Massimo di valori piatti fra tutti i parametri di una funzione: molto oltre,
/// Cranelift rifiuta la firma.
const MAX_PARAM_VALUES: usize = 1024;

fn builtin(name: &str) -> Option<Builtin> {
    Some(match name {
        "print" => Builtin::Print,
        "array" => Builtin::Array,
        "len" => Builtin::Len,
        "copy" => Builtin::Copy,
        "to_f64" => Builtin::ToF64,
        "to_i64" => Builtin::ToI64,
        "push" => Builtin::Push,
        "pop" => Builtin::Pop,
        "slice" => Builtin::Slice,
        "to_str" => Builtin::ToStr,
        "parse_i64" => Builtin::ParseI64,
        "parse_f64" => Builtin::ParseF64,
        "read_input" => Builtin::ReadInput,
        "split" => Builtin::Split,
        "sort" => Builtin::Sort,
        "swap" => Builtin::Swap,
        "index_of" => Builtin::IndexOf,
        "fields" => Builtin::Fields,
        "trim" => Builtin::Trim,
        "starts_with" => Builtin::StartsWith,
        "ends_with" => Builtin::EndsWith,
        "chr" => Builtin::Chr,
        "join" => Builtin::Join,
        "all_in" => Builtin::AllIn,
        "panic" => Builtin::Panic,
        "sqrt" => Builtin::Sqrt,
        "abs" => Builtin::Abs,
        "min" => Builtin::Min,
        "max" => Builtin::Max,
        "bit_and" => Builtin::BitAnd,
        "bit_or" => Builtin::BitOr,
        "bit_xor" => Builtin::BitXor,
        "bit_not" => Builtin::BitNot,
        "shl" => Builtin::Shl,
        "shr" => Builtin::Shr,
        "wrapping_add" => Builtin::WrappingAdd,
        "wrapping_mul" => Builtin::WrappingMul,
        _ => return None,
    })
}

/// Vero per le funzioni di libreria.
pub fn is_builtin(name: &str) -> bool {
    builtin(name).is_some()
}

/// Vero per i nomi che sono tipi o funzioni di libreria.
fn scalar_like(name: &str) -> Option<()> {
    let reserved = matches!(name, "i64" | "f64" | "bool" | "str") || builtin(name).is_some();
    reserved.then_some(())
}

fn scalar_name(s: Scalar) -> &'static str {
    match s {
        Scalar::I64 => "i64",
        Scalar::F64 => "f64",
        Scalar::Bool => "bool",
    }
}

const I64: Type = Type::Scalar(Scalar::I64);
const F64: Type = Type::Scalar(Scalar::F64);
const BOOL: Type = Type::Scalar(Scalar::Bool);

#[derive(Clone, Copy, PartialEq)]
enum VarKind {
    Let,
    Var,
    Param,
    MutParam,
    /// Un parametro `own`: come una `var`, ma è del chiamante fino alla chiamata.
    OwnParam,
    /// La parte di array di un `par for`: come un parametro `mut`.
    Part,
    ForVar,
    /// `let r = posto`: un nome immutabile di un posto altrui.
    Borrow,
    /// La `x` di `for x in`.
    Each,
}

impl VarKind {
    fn is_param(self) -> bool {
        matches!(self, VarKind::Param | VarKind::MutParam | VarKind::Part)
    }

    /// Vero per le variabili locali che possiedono il loro valore e possono cederlo.
    fn owns(self) -> bool {
        matches!(self, VarKind::Let | VarKind::Var | VarKind::OwnParam)
    }
}

/// Un `par for` di cui si sta controllando il corpo.
struct Par {
    /// Le variabili con indice minore sono esterne al corpo.
    boundary: usize,
    /// L'array diviso, che nel corpo non si può nominare.
    array: usize,
    captures: BTreeSet<usize>,
}

/// Chiamate di una funzione, per i divieti di `print` e `read_input` nei `par for`.
#[derive(Default)]
struct Calls {
    /// Il primo builtin vietato che la funzione usa.
    io: Option<&'static str>,
    callees: Vec<usize>,
}

/// `None` è un tipo sconosciuto, già segnalato.
struct Sig {
    /// (tipo, `mut`, `own`)
    params: Vec<(Option<Type>, bool, bool)>,
    ret: Option<Option<Type>>,
}

struct VarInfo {
    name: String,
    /// `None` se la dichiarazione era errata: gli usi non producono altri errori.
    ty: Option<Type>,
    kind: VarKind,
    /// Di un prestito, la variabile da cui è preso.
    source: Option<usize>,
}

/// Con `lib` il file è una libreria: `main` non serve e non si controlla che ci sia.
pub fn check(p: &Program, lines: &LineMap, lib: bool) -> Result<TProgram, Vec<Diag>> {
    let src = lines.source();
    let mut c = Checker {
        src,
        lines,
        module: false,
        types: Types::default(),
        structs: Vec::new(),
        struct_names: HashMap::new(),
        sigs: Vec::new(),
        names: HashMap::new(),
        errs: Vec::new(),
        vars: Vec::new(),
        visible: HashMap::new(),
        scope: Vec::new(),
        ret: None,
        loops: 0,
        pars: Vec::new(),
        calls: Vec::new(),
        current: 0,
        par_calls: Vec::new(),
        before: Vec::new(),
        scratch: Vec::new(),
        walked: Vec::new(),
        part_calls: Vec::new(),
        arm_names: HashSet::new(),
        laid_out: false,
        after: Vec::new(),
        hidden_names: 0,
        externs: Vec::new(),
    };
    c.calls.resize_with(p.funcs.len(), Calls::default);
    c.declare_structs(&p.structs);
    for (i, f) in p.funcs.iter().enumerate() {
        let name = &f.name.name;
        c.module = name.contains('.');
        if builtin(name).is_some()
            || name == "none"
            || c.names.contains_key(name.as_str())
            || c.struct_names.contains_key(name.as_str())
        {
            c.errs.push(Diag::new(
                "E0302",
                f.name.span,
                format!("the name `{name}` is already in use"),
            ));
        } else {
            c.names.insert(name.clone(), i);
        }
        let params = f
            .params
            .iter()
            .map(|p| (c.resolve(&p.ty), p.mutable, p.own))
            .collect();
        let ret = f.ret.as_ref().map(|t| c.resolve(t));
        c.sigs.push(Sig { params, ret });
    }
    let mut vars = Vec::with_capacity(p.funcs.len());
    let mut funcs: Vec<TFunc> = p
        .funcs
        .iter()
        .enumerate()
        .map(|(i, f)| {
            c.current = i;
            let t = c.func(f);
            vars.push(std::mem::take(&mut c.vars));
            t
        })
        .collect();
    c.print_in_par(p);
    let effects = effects::effects(&c.structs, &funcs);
    for (f, own) in funcs.iter_mut().zip(&effects) {
        f.changed = own.iter().map(|e| e.0).collect();
    }
    c.grown_parts(p, &effects);
    let main = c.names.get("main").copied();
    match main {
        None if lib => {}
        None => c.errs.push(
            Diag::new("E0305", Span::default(), "the function `main` is missing")
                .help("add `fn main() { }`"),
        ),
        Some(i) => {
            let f = &p.funcs[i];
            if !f.params.is_empty() || f.ret.is_some() {
                c.errs.push(Diag::new(
                    "E0306",
                    f.name.span,
                    "`main` has no parameters and no return value",
                ));
            }
        }
    }
    // Prima il tipo, poi la memoria: l'analisi del flusso vuole un albero intero.
    if c.errs.is_empty() {
        for (f, vars) in funcs.iter().zip(&vars) {
            let names: Vec<&str> = vars.iter().map(|v| v.name.as_str()).collect();
            let sources: Vec<Option<usize>> = vars.iter().map(|v| v.source).collect();
            memory::check(lines, f, &names, &sources, &mut c.errs);
        }
    }
    // Di una libreria si controlla soltanto: il punto d'ingresso non si usa.
    match main.or(lib.then_some(0)) {
        Some(main) if c.errs.is_empty() => Ok(TProgram {
            types: c.types,
            structs: c.structs,
            funcs,
            main,
            externs: c.externs,
        }),
        _ => Err(c.errs),
    }
}

struct Checker<'s> {
    /// Il sorgente, per i suggerimenti da incollare.
    src: &'s str,
    lines: &'s LineMap,
    /// Si sta controllando il codice di un modulo: del file principale non vede
    /// i nomi.
    module: bool,
    types: Types,
    structs: Vec<TStruct>,
    struct_names: HashMap<String, usize>,
    sigs: Vec<Sig>,
    names: HashMap<String, usize>,
    errs: Vec<Diag>,
    vars: Vec<VarInfo>,
    visible: HashMap<String, usize>,
    /// I nomi dichiarati, con ciò che nascondevano (solo dopo un E0302).
    scope: Vec<(String, Option<usize>)>,
    ret: Option<Type>,
    /// Cicli aperti dentro la funzione o il corpo di `par for` più interno.
    loops: u32,
    pars: Vec<Par>,
    calls: Vec<Calls>,
    current: usize,
    /// Chiamate fatte nel corpo di un `par for`.
    par_calls: Vec<(Span, usize)>,
    /// Indici di `posto op= v` da calcolare prima, in variabili nascoste.
    before: Vec<(usize, TExpr)>,
    /// Quelle variabili: valgono solo per un'istruzione, quindi si riusano (con
    /// molte variabili Cranelift rallenta).
    scratch: Vec<usize>,
    /// Gli array percorsi dai `for ... in` aperti.
    walked: Vec<usize>,
    /// Parti di `par for` passate intere con `mut`: (argomento, nome della
    /// parte, funzione chiamata, parametro).
    part_calls: Vec<(Span, String, usize, usize)>,
    /// I nomi dati dai rami di `match`: non si possono ridichiarare con `var`.
    arm_names: HashSet<usize>,
    /// Vero dopo che le struct e gli `enum` hanno la loro lista piatta.
    laid_out: bool,
    /// Istruzioni da aggiungere dopo quella in corso, nello stesso blocco.
    after: TBlock,
    /// Quanti nomi nascosti si sono dati.
    hidden_names: usize,
    externs: Vec<TExtern>,
}

/// Il codice di un tipo nella firma di una funzione `extern`.
fn ffi_code(t: &TypeName) -> Option<char> {
    Some(match t {
        TypeName::Value(ValueName::Scalar(Scalar::I64)) => '1',
        TypeName::Value(ValueName::Scalar(Scalar::F64)) => '2',
        TypeName::Value(ValueName::Scalar(Scalar::Bool)) => '3',
        TypeName::Value(ValueName::Str) => '4',
        TypeName::Array(elem) => match &**elem {
            TypeName::Value(ValueName::Scalar(Scalar::I64)) => '5',
            TypeName::Value(ValueName::Scalar(Scalar::F64)) => '6',
            TypeName::Value(ValueName::Str) => '7',
            _ => return None,
        },
        _ => return None,
    })
}

/// Vero per le istruzioni dopo le quali non si arriva.
fn jumps(s: &Stmt) -> bool {
    match &s.kind {
        StmtKind::Return(_) | StmtKind::Break | StmtKind::Continue | StmtKind::Fail(_) => true,
        StmtKind::Call(e) => matches!(&e.kind, ExprKind::Call(n, _) if n.name == "panic"),
        _ => false,
    }
}

/// L'espressione senza le parentesi che la avvolgono.
fn bare(e: &Expr) -> &Expr {
    match &e.kind {
        ExprKind::Paren(inner) => bare(inner),
        _ => e,
    }
}

fn is_empty_literal(e: &Expr) -> bool {
    matches!(&bare(e).kind, ExprKind::Array(items) if items.is_empty())
}

/// Vero se il tipo si ricava dall'espressione: un letterale di soli `[]` no.
fn can_infer(e: &Expr) -> bool {
    if is_none(e) {
        return false;
    }
    match &bare(e).kind {
        ExprKind::Array(items) => items.iter().any(can_infer),
        _ => true,
    }
}

impl Checker<'_> {
    fn err(&mut self, code: &'static str, span: Span, msg: impl Into<String>) {
        self.errs.push(Diag::new(code, span, msg));
    }

    fn err_help(
        &mut self,
        code: &'static str,
        span: Span,
        msg: impl Into<String>,
        help: impl Into<String>,
    ) {
        self.errs.push(Diag::new(code, span, msg).help(help));
    }

    /// Il testo del sorgente in `span`.
    fn text(&self, span: Span) -> &str {
        self.src
            .get(span.start as usize..span.end as usize)
            .unwrap_or("x")
    }

    fn declare(&mut self, name: &Ident, ty: Option<Type>, kind: VarKind) -> usize {
        let idx = self.vars.len();
        let n = &name.name;
        self.vars.push(VarInfo {
            name: n.clone(),
            ty,
            kind,
            source: None,
        });
        if builtin(n).is_some() || n == "none" || self.taken(n) || self.visible.contains_key(n) {
            self.err_help(
                "E0302",
                name.span,
                format!("the name `{n}` is already in use"),
                "choose a different name: koli does not allow redefining visible names",
            );
        }
        // Anche un nome già in uso: così dopo l'errore non ne seguono di falsi.
        let hidden = self.visible.insert(n.clone(), idx);
        self.scope.push((n.clone(), hidden));
        idx
    }

    /// Vero se `name` è una funzione o un tipo che il codice in esame vede: in un
    /// modulo, i propri hanno il prefisso.
    fn taken(&self, name: &str) -> bool {
        self.sees(name) && (self.names.contains_key(name) || self.struct_names.contains_key(name))
    }

    fn sees(&self, name: &str) -> bool {
        !self.module || name.contains('.')
    }

    /// Una variabile senza nome, per ciò che serve al codice generato.
    fn hidden(&mut self, ty: Type) -> usize {
        self.vars.push(VarInfo {
            name: String::new(),
            ty: Some(ty),
            kind: VarKind::Let,
            source: None,
        });
        self.vars.len() - 1
    }

    fn close_scope(&mut self, mark: usize) {
        for (n, hidden) in self.scope.drain(mark..).rev() {
            match hidden {
                Some(old) => self.visible.insert(n, old),
                None => self.visible.remove(&n),
            };
        }
    }

    fn lookup(&mut self, name: &Ident) -> Option<usize> {
        let found = self.visible.get(&name.name).copied();
        if found.is_none() {
            let n = &name.name;
            if self.struct_names.contains_key(n) {
                self.err(
                    "E0304",
                    name.span,
                    format!("`{n}` is a struct, not a variable"),
                );
            } else if self.names.contains_key(n) || builtin(n).is_some() {
                self.err(
                    "E0304",
                    name.span,
                    format!("`{n}` is a function, not a variable"),
                );
            } else {
                self.err("E0301", name.span, format!("unknown name `{n}`"));
            }
        }
        let idx = found?;
        for par in &mut self.pars {
            if par.array == idx {
                self.errs.push(
                    Diag::new(
                        "E0508",
                        name.span,
                        format!("`{}` is the array split by the `par for`", name.name),
                    )
                    .help("in the body use the name of the part given to this iteration"),
                );
                return None;
            }
            if idx < par.boundary {
                par.captures.insert(idx);
            }
        }
        Some(idx)
    }

    /// Vero se `var` è dichiarata fuori dal corpo del `par for` più interno.
    fn outside(&self, var: usize) -> bool {
        self.pars.last().is_some_and(|p| var < p.boundary)
    }

    /// Nel corpo di un `par for` le variabili esterne sono in sola lettura.
    fn outside_write(&mut self, var: usize, span: Span) -> bool {
        let outside = self.outside(var);
        if outside && self.walked.contains(&var) {
            // La regola del `for ... in` viene prima di quella del `par for`.
            let n = &self.vars[var].name;
            let msg =
                format!("`{n}` is being looped over by a `for ... in`: the body cannot change it");
            self.err_help("E0513", span, msg, format!("loop over a copy: `copy({n})`"));
        } else if outside {
            let msg = format!(
                "`{}` is outside the `par for`: here it is read-only",
                self.vars[var].name
            );
            self.err_help(
                "E0509",
                span,
                msg,
                "write the results in the part of the array given to this iteration",
            );
        }
        outside
    }

    /// Errore E0511 per le parti di `par for` passate a una funzione che le fa
    /// crescere o le riassegna: la parte è un pezzo di un array di altri.
    fn grown_parts(&mut self, p: &Program, effects: &effects::Effects) {
        for (span, part, f, i) in std::mem::take(&mut self.part_calls) {
            let (_, Some(why)) = effects[f][i] else {
                continue;
            };
            let line = self.lines.line_of(why.start, span.start);
            let name = &p.funcs[f].name.name;
            self.err_help(
                "E0511",
                span,
                format!(
                    "`{part}` is the part of a `par for`: `{name}` grows or reassigns it at {line}"
                ),
                "pass one of its elements, or make that function write only the elements",
            );
        }
    }

    /// Errore E0510 per le chiamate nei `par for` che arrivano a un `print`.
    fn print_in_par(&mut self, p: &Program) {
        // Ricerca a ritroso dalle funzioni con `print`: `next` è il primo passo del percorso.
        let n = self.calls.len();
        let mut callers = vec![Vec::new(); n];
        for (f, c) in self.calls.iter().enumerate() {
            for &g in &c.callees {
                callers[g].push(f);
            }
        }
        let mut reaches: Vec<bool> = self.calls.iter().map(|c| c.io.is_some()).collect();
        let mut next = vec![None; n];
        let mut queue: VecDeque<usize> = (0..n).filter(|&f| reaches[f]).collect();
        while let Some(g) = queue.pop_front() {
            for &f in &callers[g] {
                if !reaches[f] {
                    reaches[f] = true;
                    next[f] = Some(g);
                    queue.push_back(f);
                }
            }
        }
        for &(span, f) in &self.par_calls {
            if !reaches[f] {
                continue;
            }
            let mut path = String::new();
            let mut at = Some(f);
            let mut last = f;
            while let Some(f) = at {
                path.push_str(&p.funcs[f].name.name);
                path.push_str(" → ");
                last = f;
                at = next[f];
            }
            let io = self.calls[last].io.unwrap_or("print");
            self.errs.push(
                Diag::new(
                    "E0510",
                    span,
                    format!("`{io}` is not allowed in a `par for`: {path}{io}"),
                )
                .help("write the results in an array and print them after the loop"),
            );
        }
    }

    fn type_name(&self, t: Type) -> String {
        match t {
            Type::Scalar(s) => scalar_name(s).to_string(),
            Type::Str => "str".to_string(),
            Type::Struct(i) => self.structs[i].name.clone(),
            Type::Array(id) => format!("[{}]", self.type_name(self.types.elem(id))),
        }
    }

    /// Quanti valori di 8 byte occupa un tipo.
    fn width(&self, t: Type) -> usize {
        match t {
            Type::Scalar(_) => 1,
            Type::Str | Type::Array(_) => 2,
            Type::Struct(i) => self.structs[i].flat.len(),
        }
    }

    fn is_container(&self, t: Type) -> bool {
        is_container(&self.structs, t)
    }

    fn value_name(&mut self, name: &ValueName) -> Option<Type> {
        match name {
            ValueName::Scalar(s) => Some(Type::Scalar(*s)),
            ValueName::Str => Some(Type::Str),
            ValueName::Struct(n) => {
                let found = self.struct_names.get(&n.name).copied();
                if found.is_none() {
                    self.err("E0307", n.span, format!("unknown type `{}`", n.name));
                }
                found.map(Type::Struct)
            }
        }
    }

    fn resolve(&mut self, t: &TypeName) -> Option<Type> {
        match t {
            TypeName::Value(v) => self.value_name(v),
            TypeName::Optional(inner) => {
                let inner = self.resolve(inner)?;
                Some(self.wrap_type(Wrap::Optional, Some(inner)))
            }
            TypeName::Result(inner) => {
                let inner = match inner {
                    Some(t) => Some(self.resolve(t)?),
                    None => None,
                };
                Some(self.wrap_type(Wrap::Result, inner))
            }
            TypeName::Array(elem) => {
                let elem = self.resolve(elem)?;
                Some(self.types.array_of(elem))
            }
        }
    }

    /// Nomi e campi delle struct, poi i cicli, poi la lista piatta di ciascuna.
    fn declare_structs(&mut self, decls: &[Struct]) {
        for (i, d) in decls.iter().enumerate() {
            let name = &d.name.name;
            if builtin(name).is_some() || self.struct_names.contains_key(name) {
                self.err(
                    "E0302",
                    d.name.span,
                    format!("the name `{name}` is already in use"),
                );
            } else {
                self.struct_names.insert(name.clone(), i);
            }
            self.structs.push(TStruct {
                name: name.clone(),
                fields: Vec::new(),
                flat: Vec::new(),
                broken: false,
                cases: Vec::new(),
                wrapper: None,
            });
        }
        for (i, d) in decls.iter().enumerate() {
            self.module = d.name.name.contains('.');
            let fields = self.declare_fields(&d.fields);
            self.structs[i].fields = fields.into_iter().map(|f| (f.0, f.1, 0)).collect();
            let mut seen = HashSet::new();
            for case in d.cases.iter().flatten() {
                if !seen.insert(case.name.name.as_str()) {
                    let msg = format!("duplicate case `{}`", case.name.name);
                    self.err("E0309", case.name.span, msg);
                    continue;
                }
                let fields = self.declare_fields(&case.fields);
                let fields = fields.into_iter().map(|f| (f.0, f.1, Vec::new()));
                self.structs[i].cases.push(TCase {
                    name: case.name.name.clone(),
                    fields: fields.collect(),
                });
            }
        }
        self.flatten(decls);
        self.laid_out = true;
    }

    /// I campi dichiarati con un nome nuovo e un tipo noto.
    fn declare_fields(&mut self, fields: &[(Ident, TypeName)]) -> Vec<(String, Type)> {
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        for (field, ty) in fields {
            if !seen.insert(field.name.as_str()) {
                let msg = format!("duplicate field `{}`", field.name);
                self.err("E0309", field.span, msg);
                continue;
            }
            out.extend(self.resolve(ty).map(|t| (field.name.clone(), t)));
        }
        out
    }

    /// Visita in profondità senza ricorsione: una struct si completa dopo quelle
    /// che contiene direttamente. Attraverso un array ci si può contenere.
    fn flatten(&mut self, decls: &[Struct]) {
        #[derive(Clone, Copy, PartialEq)]
        enum State {
            New,
            Open,
            Done,
        }
        let count = self.structs.len();
        let mut state = vec![State::New; count];
        // Struct fallite: non si segnala di nuovo chi le usa.
        let mut bad = vec![false; count];
        // Di ogni struct o `enum`, i tipi che contiene direttamente.
        let held: Vec<Vec<Type>> = self
            .structs
            .iter()
            .map(|s| {
                let fields = s.fields.iter().map(|f| f.1);
                let cases = s.cases.iter().flat_map(|c| c.fields.iter().map(|f| f.1));
                fields.chain(cases).collect()
            })
            .collect();
        for root in 0..count {
            if state[root] != State::New {
                continue;
            }
            state[root] = State::Open;
            let mut stack = vec![(root, 0)];
            while let Some(&(s, k)) = stack.last() {
                if let Some(&ty) = held[s].get(k) {
                    stack.last_mut().expect("pila").1 += 1;
                    let Type::Struct(t) = ty else { continue };
                    match state[t] {
                        State::New => {
                            state[t] = State::Open;
                            stack.push((t, 0));
                        }
                        State::Open => {
                            // Un `T?` non ha un posto nel sorgente: vale chi lo contiene.
                            let t = stack
                                .iter()
                                .rev()
                                .map(|x| x.0)
                                .chain([t])
                                .find(|&x| x < decls.len() && t >= decls.len())
                                .unwrap_or(t);
                            let span = decls[t].name.span;
                            let name = &self.structs[t].name;
                            let what = self.kind_name(t);
                            let msg = format!("{what} `{name}` contains itself");
                            let help = format!("the field can be an array: `[{name}]`");
                            self.err_help("E0406", span, msg, help);
                            // Ogni struct ancora aperta è nel ciclo o lo usa.
                            for &(open, _) in &stack {
                                bad[open] = true;
                            }
                        }
                        State::Done => {}
                    }
                    continue;
                }
                stack.pop();
                state[s] = State::Done;
                if bad[s] {
                    continue;
                }
                if held[s]
                    .iter()
                    .any(|&t| matches!(t, Type::Struct(t) if bad[t]))
                {
                    bad[s] = true;
                    continue;
                }
                let flat_len = if self.structs[s].cases.is_empty() {
                    self.lay_struct(s)
                } else {
                    self.lay_enum(s)
                };
                if flat_len > MAX_FLAT && s < decls.len() {
                    bad[s] = true;
                    let name = &self.structs[s].name;
                    let what = self.kind_name(s);
                    let msg = format!(
                        "{what} `{name}` has more than {MAX_FLAT} values: a `str` or an array takes 2"
                    );
                    let help = "put values of the same type in an array `[T]`: it counts as two, whatever its length";
                    self.err_help("E0407", decls[s].name.span, msg, help);
                }
            }
        }
        for (s, bad) in self.structs.iter_mut().zip(bad) {
            s.broken = bad;
        }
    }

    fn kind_name(&self, s: usize) -> &'static str {
        if self.structs[s].cases.is_empty() {
            "struct"
        } else {
            "enum"
        }
    }

    /// I valori di 8 byte di un tipo, nell'ordine in cui stanno in memoria.
    fn leaves(&self, t: Type) -> Vec<Leaf> {
        match t {
            Type::Scalar(s) => vec![Leaf::Scalar(s)],
            Type::Str => vec![Leaf::Str, Leaf::StrTail],
            Type::Array(id) => vec![Leaf::Ptr(id), Leaf::Len],
            Type::Struct(t) => self.structs[t].flat.clone(),
        }
    }

    /// La lista piatta di una struct: i campi uno dopo l'altro. Ne ritorna la
    /// lunghezza, anche oltre il limite.
    fn lay_struct(&mut self, s: usize) -> usize {
        let mut flat = Vec::new();
        let mut offsets = Vec::new();
        for &(_, ty, _) in &self.structs[s].fields {
            offsets.push(flat.len());
            flat.extend(self.leaves(ty));
            // Fermarsi qui: struct che raddoppiano crescono in modo esponenziale.
            if flat.len() > MAX_FLAT {
                return flat.len();
            }
        }
        for (field, offset) in self.structs[s].fields.iter_mut().zip(offsets) {
            field.2 = offset;
        }
        let n = flat.len();
        self.structs[s].flat = flat;
        n
    }

    /// La lista piatta di un `enum`: l'etichetta e i posti che i casi si
    /// dividono. Ogni classe di foglie (scalari, stringhe, array di un dato tipo
    /// di elemento) ha i suoi, quanti ne vuole il caso che ne usa di più.
    fn lay_enum(&mut self, s: usize) -> usize {
        // Un `T?` aggiunge un'etichetta a ciò che era già nel limite.
        let limit = if self.structs[s].wrapper.is_some() {
            usize::MAX
        } else {
            MAX_FLAT
        };
        let tag = Leaf::Scalar(Scalar::I64);
        let mut flat = vec![tag];
        // Di ogni classe, i posti già aperti.
        let mut classes: Vec<(Leaf, Vec<usize>)> = Vec::new();
        let mut laid = Vec::new();
        for case in &self.structs[s].cases {
            let mut used = vec![0; classes.len()];
            let mut fields = Vec::new();
            for &(_, ty, _) in &case.fields {
                let mut slots: Vec<usize> = Vec::new();
                for leaf in self.leaves(ty) {
                    // La seconda parola sta subito dopo la prima.
                    if matches!(leaf, Leaf::Len | Leaf::StrTail) {
                        slots.extend(slots.last().map(|p| p + 1));
                        continue;
                    }
                    // Ogni scalare si conserva in un posto `i64`, bit per bit.
                    let class = match leaf {
                        Leaf::Scalar(_) => tag,
                        other => other,
                    };
                    let c = match classes.iter().position(|x| x.0 == class) {
                        Some(c) => c,
                        None => {
                            classes.push((class, Vec::new()));
                            used.push(0);
                            classes.len() - 1
                        }
                    };
                    if used[c] == classes[c].1.len() {
                        classes[c].1.push(flat.len());
                        flat.push(class);
                        match class {
                            Leaf::Ptr(_) => flat.push(Leaf::Len),
                            Leaf::Str => flat.push(Leaf::StrTail),
                            Leaf::Scalar(_) | Leaf::Len | Leaf::StrTail => {}
                        }
                    }
                    slots.push(classes[c].1[used[c]]);
                    used[c] += 1;
                }
                fields.push(slots);
                if flat.len() > limit {
                    return flat.len();
                }
            }
            laid.push(fields);
        }
        for (case, fields) in self.structs[s].cases.iter_mut().zip(laid) {
            for (field, slots) in case.fields.iter_mut().zip(fields) {
                field.2 = slots;
            }
        }
        let n = flat.len();
        self.structs[s].flat = flat;
        n
    }

    /// L'indice del tipo, se `name` è un `enum` e non una variabile visibile.
    fn enum_named(&self, name: &str) -> Option<usize> {
        if self.visible.contains_key(name) || !self.sees(name) {
            return None;
        }
        let s = *self.struct_names.get(name)?;
        (!self.structs[s].cases.is_empty()).then_some(s)
    }

    /// `Nome.caso(v, ...)` o `Nome.caso`.
    fn variant(
        &mut self,
        name: &Ident,
        case: &Ident,
        values: &[Expr],
        span: Span,
    ) -> Option<TExpr> {
        let n = &name.name;
        let found = self.enum_named(n).filter(|&s| !self.structs[s].broken);
        let Some(s) = found else {
            for e in values.iter().filter(|e| !is_empty_literal(e)) {
                self.expr(e);
            }
            if self.visible.contains_key(n) {
                let msg = format!("`{n}` is a variable: it has no methods");
                let help = format!("chiama `{}({n}, ...)`", case.name);
                self.err_help("E0303", case.span, msg, help);
            } else if self.enum_named(n).is_none() {
                self.err("E0307", name.span, format!("`{n}` is not an `enum`"));
            }
            return None;
        };
        let Some(k) = self.structs[s]
            .cases
            .iter()
            .position(|c| c.name == case.name)
        else {
            let list: Vec<&str> = self.structs[s]
                .cases
                .iter()
                .map(|c| c.name.as_str())
                .collect();
            let help = format!("the cases are: {}", list.join(", "));
            let msg = format!("`{n}` has no case `{}`", case.name);
            self.err_help("E0308", case.span, msg, help);
            return None;
        };
        let types: Vec<Type> = self.structs[s].cases[k]
            .fields
            .iter()
            .map(|f| f.1)
            .collect();
        if types.len() != values.len() {
            let msg = format!(
                "`{n}.{}` takes {} values, got {}",
                case.name,
                types.len(),
                values.len()
            );
            self.err("E0402", case.span, msg);
            return None;
        }
        let mut out = Vec::with_capacity(types.len());
        for (e, want) in values.iter().zip(types) {
            let v = self.value(e, Some(want));
            let v = v.and_then(|v| {
                self.same(v.ty?, want, e.span)?;
                self.own(v)
            });
            out.extend(v);
        }
        (out.len() == values.len()).then_some(TExpr {
            kind: TKind::Variant(k, out),
            ty: Some(Type::Struct(s)),
            pos: span.start,
            end: span.end,
        })
    }

    /// Tipo e posto del campo `f` di `ty`.
    fn field(&mut self, ty: Type, f: &Ident) -> Option<(Type, usize)> {
        if matches!(ty, Type::Struct(s) if self.structs[s].broken) {
            return None;
        }
        let found = match ty {
            Type::Struct(s) => self.structs[s]
                .fields
                .iter()
                .find(|x| x.0 == f.name)
                .map(|x| (x.1, x.2)),
            _ => None,
        };
        if found.is_none() {
            let msg = format!("`{}` has no field `{}`", self.type_name(ty), f.name);
            self.err("E0308", f.span, msg);
        }
        found
    }

    /// Il corpo di una funzione `extern`: passa i parametri alla libreria e rende
    /// la risposta.
    fn external(&mut self, f: &Func, x: &External) -> TBlock {
        let mut signature = String::new();
        for p in &f.params {
            match ffi_code(&p.ty) {
                Some(code) if !p.mutable && !p.own => signature.push(code),
                _ => self.err_help(
                    "E0903",
                    p.name.span,
                    format!("`{}` cannot be passed to an `extern` function", p.name.name),
                    "allowed: `i64`, `f64`, `bool`, `str`, `[i64]`, `[f64]`, `[str]`, without `mut` or `own`",
                ),
            }
        }
        signature.push('>');
        let (wrap, base) = match &f.ret {
            None => (None, None),
            Some(TypeName::Optional(t)) => (Some('?'), Some(&**t)),
            Some(TypeName::Result(t)) => (Some('!'), t.as_deref()),
            Some(t) => (None, Some(t)),
        };
        signature.extend(wrap);
        if let Some(t) = base {
            match ffi_code(t) {
                Some(code) => signature.push(code),
                None => self.err_help(
                    "E0903",
                    f.name.span,
                    format!("`{}` returns a type that a library cannot give", f.name.name),
                    "allowed: `i64`, `f64`, `bool`, `str`, `[i64]`, `[f64]`, `[str]`, also with `?` or `!`",
                ),
            }
        }
        let name = f.name.name.rsplit('.').next().unwrap_or_default();
        let koli = x.library == "koli";
        if koli {
            let wanted = native::signature(name);
            if wanted != Some(signature.as_str()) {
                let msg = match wanted {
                    Some(_) => format!("wrong declaration of the native function `{name}`"),
                    None => format!("koli has no native function `{name}`"),
                };
                self.err("E0903", f.name.span, msg);
            }
        }
        // Un extern scrive, legge e non è puro: in un `par for` è come `print`.
        // Le matematiche native lo sono.
        if !koli || native::math_op(name).is_none() {
            self.calls[self.current].io = Some("extern function");
        }
        let value = TExpr {
            kind: TKind::Extern(self.externs.len()),
            ty: self.ret,
            pos: f.name.span.start,
            end: f.name.span.end,
        };
        self.externs.push(TExtern {
            func: self.current,
            library: x.library.clone(),
            name: name.to_string(),
            signature,
        });
        vec![if self.ret.is_some() {
            TStmt::Return(Some(value))
        } else {
            TStmt::Call(value)
        }]
    }

    fn func(&mut self, f: &Func) -> TFunc {
        self.module = f.name.name.contains('.');
        self.vars.clear();
        self.arm_names.clear();
        self.visible.clear();
        self.scope.clear();
        let ret = self.sigs[self.current].ret;
        self.ret = ret.flatten();
        self.loops = 0;
        self.pars.clear();
        self.scratch.clear();
        self.walked.clear();
        for (i, p) in f.params.iter().enumerate() {
            let ty = self.sigs[self.current].params[i].0;
            let kind = if p.mutable {
                VarKind::MutParam
            } else if p.own {
                VarKind::OwnParam
            } else {
                VarKind::Param
            };
            self.declare(&p.name, ty, kind);
        }
        let values: usize = self
            .vars
            .iter()
            .map(|v| v.ty.map_or(1, |t| self.width(t)))
            .sum();
        if values > MAX_PARAM_VALUES {
            self.err_help(
                "E0407",
                f.name.span,
                format!("the parameters of `{}` are too large: {values} values, at most {MAX_PARAM_VALUES}", f.name.name),
                "collect the values in an array",
            );
        }
        let (mut body, mut ends) = match &f.external {
            Some(x) => (self.external(f, x), true),
            None => self.block(&f.body),
        };
        // Di `-> !` arrivare in fondo è riuscire.
        let unit = self
            .ret
            .filter(|&t| self.wrapper(t) == Some((Wrap::Result, None)));
        if let Some(ret) = unit.filter(|_| !ends) {
            body.push(self.succeed(ret, f.name.span));
            ends = true;
        }
        if f.ret.is_some() && !ends {
            self.err_help(
                "E0603",
                f.name.span,
                format!("not every path of `{}` ends with `return`", f.name.name),
                "add a `return` at the end of the function",
            );
        }
        TFunc {
            params: f.params.len(),
            muts: f.params.iter().map(|p| p.mutable).collect(),
            owns: f.params.iter().map(|p| p.own).collect(),
            changed: Vec::new(),
            locals: self.vars.iter().map(|v| v.ty.unwrap_or(I64)).collect(),
            ret: self.ret,
            body,
        }
    }

    /// Ritorna il blocco e se ogni percorso al suo interno termina con `return`.
    fn block(&mut self, b: &Block) -> (TBlock, bool) {
        let mark = self.scope.len();
        let mut out = Vec::new();
        let mut returns = false;
        let mut jumped = false;
        let mut reported = false;
        for s in b {
            if jumped && !reported {
                self.err("E0602", s.span, "unreachable statement");
                reported = true;
            }
            let ends = self.stmt_into(s, &mut out);
            returns |= ends;
            jumped |= jumps(s);
        }
        self.close_scope(mark);
        (out, returns)
    }

    /// Un'istruzione e quelle che ne seguono nello stesso blocco.
    fn stmt_into(&mut self, s: &Stmt, out: &mut TBlock) -> bool {
        let (t, ends) = self.stmt(s);
        out.extend(t);
        out.append(&mut self.after);
        ends
    }

    /// `x = e else return` e `return e else continue`: il valore passa da un
    /// nome nascosto, dichiarato come da `let x = e else ...`.
    fn through_hidden(
        &mut self,
        value: &Expr,
        body: &Block,
        keyword: Span,
    ) -> (Option<TStmt>, Expr) {
        self.hidden_names += 1;
        let name = Ident {
            name: format!("#{}", self.hidden_names),
            span: value.span,
        };
        let taken = Taken {
            mutable: false,
            name: &name,
            value,
            keyword,
        };
        let stmt = self.let_else(&taken, None, None, body);
        let read = Expr {
            kind: ExprKind::Var(name),
            span: value.span,
        };
        (stmt, read)
    }

    fn stmt(&mut self, s: &Stmt) -> (Option<TStmt>, bool) {
        let t = match &s.kind {
            StmtKind::Assign {
                target,
                op: None,
                value:
                    Expr {
                        kind: ExprKind::ElseExit(value, body, keyword),
                        ..
                    },
            } => {
                let (first, read) = self.through_hidden(value, body, *keyword);
                // Prima ciò che segue il `match`, poi l'assegnazione.
                let then = match &target.kind {
                    ExprKind::Var(name) => self.assign(name, &read),
                    _ => self.store(target, &read),
                };
                self.after.extend(then);
                return (first, false);
            }
            StmtKind::Return(Some(Expr {
                kind: ExprKind::ElseExit(value, body, keyword),
                ..
            })) => {
                let (first, read) = self.through_hidden(value, body, *keyword);
                let then = self.ret_stmt(s.span, Some(&read));
                self.after.extend(then);
                return (first, true);
            }
            StmtKind::IfLet {
                mutable,
                name,
                value,
                then,
                err,
                els,
                keyword,
            } => {
                let taken = Taken {
                    mutable: *mutable,
                    name,
                    value,
                    keyword: *keyword,
                };
                return self.if_let(&taken, then, err.as_ref(), els.as_ref());
            }
            StmtKind::WhileLet {
                mutable,
                name,
                value,
                body,
                keyword,
            } => {
                let taken = Taken {
                    mutable: *mutable,
                    name,
                    value,
                    keyword: *keyword,
                };
                self.while_let(&taken, body)
            }
            StmtKind::LetElse {
                mutable,
                name,
                ty,
                value,
                err,
                body,
                keyword,
            } => {
                let taken = Taken {
                    mutable: *mutable,
                    name,
                    value,
                    keyword: *keyword,
                };
                self.let_else(&taken, ty.as_ref(), err.as_ref(), body)
            }
            StmtKind::CallElse { call, err, body } => self.call_else(call, err.as_ref(), body),
            StmtKind::Match(m) => return self.match_of(m, Yield::Nothing),
            StmtKind::Fail(text) => return (self.fail_stmt(s.span, text), true),
            StmtKind::Let {
                mutable,
                name,
                ty,
                value:
                    Expr {
                        kind: ExprKind::Match(m),
                        ..
                    },
            } => {
                let bind = Yield::Bind {
                    mutable: *mutable,
                    name,
                    ty: ty.as_ref(),
                };
                return (self.match_of(m, bind).0, false);
            }
            StmtKind::Assign {
                target,
                op: None,
                value:
                    Expr {
                        kind: ExprKind::Match(m),
                        ..
                    },
            } => return (self.match_of(m, Yield::Assign(target)).0, false),
            StmtKind::Return(Some(Expr {
                kind: ExprKind::Match(m),
                ..
            })) => return (self.match_of(m, Yield::Return(s.span)).0, true),
            StmtKind::Let {
                mutable,
                name,
                ty,
                value,
            } => self.binding(*mutable, name, ty.as_ref(), value),
            StmtKind::Assign { target, op, value } => match (&target.kind, op) {
                (ExprKind::Var(name), None) => self.assign(name, value),
                (_, None) => self.store(target, value),
                (_, Some(op)) => self.compound(target, *op, value),
            },
            StmtKind::ForEach {
                index,
                name,
                source,
                body,
            } => self.for_each(index.as_ref(), name, source, body),
            StmtKind::Call(e) => {
                let t = self.call_stmt(e);
                let ends = matches!(&e.kind, ExprKind::Call(n, _) if n.name == "panic");
                return (t, ends);
            }
            StmtKind::If { arms, els } => {
                let mut all = true;
                let mut out = Vec::new();
                for (cond, body) in arms {
                    let c = self.expect(cond, BOOL);
                    let (b, ends) = self.block(body);
                    all &= ends;
                    out.extend(c.map(|c| (c, b)));
                }
                let els = els.as_ref().map(|b| {
                    let (b, ends) = self.block(b);
                    all &= ends;
                    b
                });
                let ends = all && els.is_some();
                return (Some(TStmt::If(out, els)), ends);
            }
            StmtKind::While { cond, body } => {
                let c = self.expect(cond, BOOL);
                self.loops += 1;
                let (b, _) = self.block(body);
                self.loops -= 1;
                c.map(|c| TStmt::While(c, b))
            }
            StmtKind::For {
                name,
                start,
                end,
                body,
            } => {
                let a = self.expect(start, I64);
                let b = self.expect(end, I64);
                let mark = self.scope.len();
                let var = self.declare(name, Some(I64), VarKind::ForVar);
                self.loops += 1;
                let (body, _) = self.block(body);
                self.loops -= 1;
                self.close_scope(mark);
                a.zip(b).map(|(start, end)| TStmt::For {
                    var,
                    start,
                    end,
                    body,
                })
            }
            StmtKind::ParFor {
                name,
                start,
                end,
                row,
                array,
                by,
                body,
            } => self.par_for(name, (start, end, by), row, array, body),
            StmtKind::Break | StmtKind::Continue => {
                if self.loops == 0 {
                    // Fuori da un ciclo interno, `continue` passa al giro del `par for`.
                    if self.pars.is_empty() {
                        self.err("E0601", s.span, "`break` and `continue` only inside a loop");
                    } else if matches!(s.kind, StmtKind::Break) {
                        self.err_help(
                            "E0605",
                            s.span,
                            "`break` cannot leave a `par for`",
                            "use `continue` to go to the next iteration",
                        );
                    }
                }
                Some(match s.kind {
                    StmtKind::Break => TStmt::Break,
                    _ => TStmt::Continue,
                })
            }
            StmtKind::Return(v) => return (self.ret_stmt(s.span, v.as_ref()), true),
        };
        (t, false)
    }

    /// `let` e `var`: possiede il valore, oppure lo prende in prestito.
    fn binding(
        &mut self,
        mutable: bool,
        name: &Ident,
        ty: Option<&TypeName>,
        value: &Expr,
    ) -> Option<TStmt> {
        let v = match ty {
            Some(t) => self.annotated(t, value),
            None => self.expr(value),
        };
        let kind = if mutable { VarKind::Var } else { VarKind::Let };
        let Some((v, t)) = v.and_then(|v| v.ty.map(|t| (v, t))) else {
            self.declare(name, None, kind);
            return None;
        };
        if !self.is_container(t) {
            let idx = self.declare(name, Some(t), kind);
            return Some(TStmt::Let(idx, v));
        }
        // Un nome intero posseduto si cede; un posto o un prestito si prestano.
        let source = match &v.kind {
            TKind::Var(x) if !self.vars[*x].kind.owns() => Some(*x),
            TKind::Place(p) => p.var(),
            _ => None,
        };
        let Some(source) = source else {
            let v = self.own(v);
            let idx = self.declare(name, Some(t), kind);
            return v.map(|v| TStmt::Let(idx, v));
        };
        let whole = matches!(v.kind, TKind::Var(_));
        let in_parameter = matches!(self.vars[source].kind, VarKind::MutParam | VarKind::Part);
        if mutable || (whole && in_parameter) {
            let text = self.text(v.span()).to_string();
            let msg = if mutable {
                format!("`{text}` is borrowed: it cannot become a `var`")
            } else {
                format!("`{text}` is a `mut` parameter: it cannot be moved")
            };
            self.err_help("E0515", v.span(), msg, format!("write `copy({text})`"));
            self.declare(name, Some(t), kind);
            return None;
        }
        let idx = self.declare(name, Some(t), VarKind::Borrow);
        self.vars[idx].source = Some(source);
        Some(TStmt::Borrow(idx, v))
    }

    /// `: T = valore`: il tipo dev'essere quello del valore, e lo dà a `[]`.
    fn annotated(&mut self, ty: &TypeName, value: &Expr) -> Option<TExpr> {
        let t = self.resolve(ty)?;
        let v = match (&bare(value).kind, t) {
            // Anche `[[], []]` prende il tipo da quello scritto.
            (ExprKind::Array(items), Type::Array(id)) if !items.is_empty() => {
                let elem = self.types.elem(id);
                self.literal(items, Some(elem), value.span)?
            }
            _ => self.value(value, Some(t))?,
        };
        // Una chiamata senza valore la segnala `expr`.
        self.same(v.ty?, t, value.span)?;
        Some(v)
    }

    /// Come `expr`, ma dove il tipo atteso è noto `[]` è un array vuoto.
    fn value(&mut self, e: &Expr, want: Option<Type>) -> Option<TExpr> {
        if let Some(want) = want.filter(|&t| self.wrapper(t).is_some()) {
            return self.wrapped(e, want);
        }
        if !is_empty_literal(e) {
            return self.expr(e);
        }
        match want {
            Some(t @ Type::Array(_)) => Some(TExpr {
                kind: TKind::Array(Vec::new()),
                ty: Some(t),
                pos: e.span.start,
                end: e.span.end,
            }),
            Some(t) => {
                let msg = format!("wrong type: expected `{}`, found `[]`", self.type_name(t));
                self.err("E0401", e.span, msg);
                None
            }
            None => {
                self.unknown_empty(e.span);
                None
            }
        }
    }

    fn unknown_empty(&mut self, span: Span) {
        self.err_help(
            "E0409",
            span,
            "the type of `[]` is not known here",
            "first write `var a: [i64] = []`, with the right type",
        );
    }

    /// Un valore che chi lo riceve possiede: di un contenitore si cede una
    /// variabile locale, o si passa un valore senza nome.
    fn own(&mut self, mut v: TExpr) -> Option<TExpr> {
        if !v.ty.is_some_and(|t| self.is_container(t)) {
            return Some(v);
        }
        let borrowed = match v.kind {
            TKind::Var(x) if self.vars[x].kind.owns() => {
                if self.outside_write(x, v.span()) {
                    return None;
                }
                v.kind = TKind::Move(x);
                false
            }
            TKind::Var(_) | TKind::Place(_) => true,
            TKind::Int(_)
            | TKind::Float(_)
            | TKind::Bool(_)
            | TKind::Str(_)
            | TKind::Move(_)
            | TKind::Mut(_)
            | TKind::Call(..)
            | TKind::Build(_)
            | TKind::Variant(..)
            | TKind::Else(..)
            | TKind::IsNone(_)
            | TKind::Try(_)
            | TKind::Payload { .. }
            | TKind::Builtin(..)
            | TKind::Extern(_)
            | TKind::Array(_)
            | TKind::Neg(_)
            | TKind::Not(_)
            | TKind::Chain(..) => false,
        };
        if borrowed {
            let text = self.text(v.span()).to_string();
            let help = match v.kind {
                TKind::Var(x) if self.vars[x].kind == VarKind::Param => format!(
                    "declare `{}`, or write `copy({text})`",
                    self.own_signature(x)
                ),
                _ => format!("write `copy({text})`"),
            };
            self.err_help(
                "E0515",
                v.span(),
                format!("`{text}` is borrowed: it cannot be moved"),
                help,
            );
            return None;
        }
        Some(v)
    }

    /// La firma della funzione corrente con il parametro `var` dichiarato `own`.
    fn own_signature(&self, var: usize) -> String {
        let name = self
            .names
            .iter()
            .find(|x| *x.1 == self.current)
            .map_or("f", |x| x.0.as_str());
        let params: Vec<String> = self.sigs[self.current]
            .params
            .iter()
            .enumerate()
            .map(|(i, &(ty, mutable, own))| {
                let mode = if mutable {
                    "mut "
                } else if own || i == var {
                    "own "
                } else {
                    ""
                };
                let ty = ty.map_or_else(String::new, |t| self.type_name(t));
                format!("{}: {mode}{ty}", self.vars[i].name)
            })
            .collect();
        let ret = self
            .ret
            .map_or_else(String::new, |t| format!(" -> {}", self.type_name(t)));
        format!("fn {name}({}){ret}", params.join(", "))
    }

    fn par_for(
        &mut self,
        name: &Ident,
        (start, end, by): (&Expr, &Expr, &Expr),
        row: &Ident,
        array: &Ident,
        body: &Block,
    ) -> Option<TStmt> {
        // Estremi e `by` si controllano fuori dal corpo, dove l'array è ancora visibile.
        let start = self.expect(start, I64);
        let end = self.expect(end, I64);
        let by = self.expect(by, I64);
        let target = self.lookup(array).and_then(|idx| {
            let (ty, kind) = (self.vars[idx].ty?, self.vars[idx].kind);
            let n = &array.name;
            let Type::Array(_) = ty else {
                self.err("E0401", array.span, format!("`{n}` is not an array"));
                return None;
            };
            if self.outside_write(idx, array.span) {
                return None;
            }
            let divides = matches!(
                kind,
                VarKind::Var | VarKind::MutParam | VarKind::OwnParam | VarKind::Part
            );
            if !divides {
                self.err_help(
                    "E0507",
                    array.span,
                    format!("`{n}` cannot be changed"),
                    "the array must be a `var` or a `mut` parameter",
                );
                return None;
            }
            Some((idx, ty))
        });
        self.pars.push(Par {
            boundary: self.vars.len(),
            array: target.map_or(usize::MAX, |t| t.0),
            captures: BTreeSet::new(),
        });
        let loops = std::mem::take(&mut self.loops);
        // Le variabili nascoste di fuori non si usano dentro.
        let scratch = std::mem::take(&mut self.scratch);
        let mark = self.scope.len();
        let var = self.declare(name, Some(I64), VarKind::ForVar);
        // La parte di array si comporta come un parametro array `mut`.
        let row = self.declare(row, target.map(|t| t.1), VarKind::Part);
        let (body, _) = self.block(body);
        self.close_scope(mark);
        self.loops = loops;
        self.scratch = scratch;
        let captures = self.pars.pop()?.captures.into_iter().collect();
        Some(TStmt::ParFor(Box::new(TParFor {
            var,
            row,
            array: target?.0,
            start: start?,
            end: end?,
            by: by?,
            body,
            captures,
            span: array.span,
        })))
    }

    /// Il posto scritto da `e`: un nome, o un valore senza nome, seguito da campi
    /// e indici.
    fn place(&mut self, e: &Expr) -> Option<(Place, Type)> {
        enum Link<'a> {
            Index(&'a Expr),
            Field(&'a Ident),
        }
        let mut links = Vec::new();
        let mut base = e;
        loop {
            match &base.kind {
                ExprKind::Index(of, i) => {
                    links.push(Link::Index(i));
                    base = of;
                }
                ExprKind::Field(of, f) => {
                    links.push(Link::Field(f));
                    base = of;
                }
                ExprKind::Paren(inner) => base = inner,
                _ => break,
            }
        }
        links.reverse();
        // Prima tutti gli indici, da sinistra.
        let indices: Vec<Option<TExpr>> = links
            .iter()
            .filter_map(|l| match l {
                Link::Index(i) => Some(*i),
                Link::Field(_) => None,
            })
            .map(|i| self.expect(i, I64))
            .collect();
        let (root, mut ty, span, name) = match &base.kind {
            ExprKind::Var(name) => {
                let idx = self.lookup(name)?;
                let ty = self.vars[idx].ty?;
                (Root::Var(idx), ty, name.span, Some(&name.name))
            }
            _ => {
                let v = self.expr(base)?;
                let ty = v.ty?;
                (Root::Temp(Box::new(v)), ty, base.span, None)
            }
        };
        let temporary = matches!(root, Root::Temp(_));
        let mut indices = indices.into_iter();
        let mut steps = Vec::with_capacity(links.len());
        for link in links {
            let kind = match link {
                Link::Index(_) => {
                    let index = Box::new(indices.next()??);
                    match ty {
                        Type::Array(id) => {
                            ty = self.types.elem(id);
                            StepKind::Index(index)
                        }
                        // Di un valore senza nome si legge solo un elemento o un campo.
                        Type::Str if !(temporary && steps.is_empty()) => {
                            ty = I64;
                            StepKind::Byte(index)
                        }
                        Type::Str => {
                            self.err_help(
                                "E0401",
                                span,
                                "a `str` without a name cannot be indexed",
                                "save it first with `let`",
                            );
                            return None;
                        }
                        _ => {
                            if self.not_unwrapped(ty, base.span) {
                                return None;
                            }
                            let what = match name {
                                Some(n) if steps.is_empty() => format!("`{n}`"),
                                _ => format!("`{}`", self.type_name(ty)),
                            };
                            self.err("E0401", span, format!("{what} is not an array"));
                            return None;
                        }
                    }
                }
                Link::Field(f) => {
                    if self.not_unwrapped(ty, base.span) {
                        return None;
                    }
                    let (next, offset) = self.field(ty, f)?;
                    ty = next;
                    StepKind::Field(offset)
                }
            };
            steps.push(Step { kind, ty });
        }
        if temporary && self.is_container(ty) {
            let whole = self.text(base.span).to_string();
            let msg = format!(
                "only plain values can be read from a value without a name, not `{}`",
                self.type_name(ty)
            );
            let help = format!("save it first: `let t = {whole}`");
            self.err_help("E0515", e.span, msg, help);
            return None;
        }
        let place = Place {
            root,
            steps,
            pos: span.start,
            end: span.end,
        };
        Some((place, ty))
    }

    /// La radice di un posto in cui si scrive.
    fn root_name(place: &Place) -> (usize, Span) {
        let var = place.var().expect("si scrive solo a partire da un nome");
        (var, place.span())
    }

    /// Vero se si può scrivere in un campo o in un elemento di `place`.
    fn writable(&mut self, place: &Place) -> bool {
        let (var, span) = Self::root_name(place);
        let n = self.vars[var].name.clone();
        if ends_in_byte(place) {
            self.err_help(
                "E0502",
                span,
                format!("`{n}` contains a `str`, which is immutable"),
                "build a new string with `slice` and `+`",
            );
            return false;
        }
        if self.outside_write(var, span) {
            return false;
        }
        let element = place.has_index();
        let kind = self.vars[var].kind;
        let ok = match kind {
            VarKind::Var | VarKind::MutParam | VarKind::OwnParam => true,
            VarKind::Part => element,
            _ => false,
        };
        if ok {
            return true;
        }
        let msg = if element {
            format!("the elements of `{n}` are read-only")
        } else {
            format!("`{n}` is immutable")
        };
        let help = match kind {
            _ if self.arm_names.contains(&var) => self.copy_of_arm(var),
            VarKind::Borrow | VarKind::Each => {
                format!("`{n}` is borrowed: to change it make a copy with `var x = copy({n})`")
            }
            VarKind::Param => {
                let t = self.vars[var]
                    .ty
                    .map_or_else(String::new, |t| self.type_name(t));
                format!("declare the parameter `{n}: mut {t}`")
            }
            _ if element => format!("declare it with `var {n} = ...`"),
            _ => "copy it to a `var` to change its fields".to_string(),
        };
        self.err_help("E0502", span, msg, help);
        false
    }

    fn assign(&mut self, name: &Ident, value: &Expr) -> Option<TStmt> {
        let want = self.visible.get(&name.name).and_then(|&i| self.vars[i].ty);
        let v = self.value(value, want);
        let (idx, ty) = self.var_target(name)?;
        let v = v?;
        self.same(v.ty?, ty, value.span)?;
        let v = self.own(v)?;
        Some(TStmt::Assign {
            var: idx,
            value: v,
            span: name.span,
        })
    }

    /// Un nome che in questo punto non è in uso, a partire da `base`.
    fn unused_name(&self, base: &str) -> String {
        (2..)
            .map(|i| format!("{base}{i}"))
            .find(|n| {
                !self.visible.contains_key(n)
                    && !self.names.contains_key(n)
                    && !self.struct_names.contains_key(n)
                    && scalar_like(n).is_none()
            })
            .expect("un nome libero")
    }

    /// Una variabile che si può riassegnare.
    fn var_target(&mut self, name: &Ident) -> Option<(usize, Type)> {
        let idx = self.lookup(name)?;
        let (ty, kind) = (self.vars[idx].ty?, self.vars[idx].kind);
        let n = &name.name;
        if self.outside_write(idx, name.span) {
            return None;
        }
        if kind == VarKind::MutParam {
            return Some((idx, ty));
        }
        if self.is_container(ty) && kind.is_param() {
            let t = self.type_name(ty);
            self.err_help(
                "E0503",
                name.span,
                format!("the parameter `{n}` cannot be reassigned"),
                match kind {
                    VarKind::Part => format!("write its elements: `{n}[i] = ...`"),
                    _ => format!("declare the parameter `{n}: mut {t}`"),
                },
            );
            return None;
        }
        if !matches!(kind, VarKind::Var | VarKind::OwnParam) {
            let arm = self.arm_names.contains(&idx);
            let help = match kind {
                _ if arm => {
                    let new = self.unused_name(n);
                    let value = if self.is_container(ty) {
                        format!("copy({n})")
                    } else {
                        n.clone()
                    };
                    format!("use another name: `var {new} = {value}`, then change `{new}`")
                }
                VarKind::Param | VarKind::ForVar | VarKind::Each => {
                    let new = self.unused_name(n);
                    if self.is_container(ty) {
                        format!("copy it with another name, `var {new} = copy({n})`")
                    } else {
                        format!("use another name: `var {new} = {n}`, then change `{new}`")
                    }
                }
                _ => format!("declare it with `var {n} = ...`"),
            };
            self.err_help("E0502", name.span, format!("`{n}` is immutable"), help);
            return None;
        }
        Some((idx, ty))
    }

    fn store(&mut self, target: &Expr, value: &Expr) -> Option<TStmt> {
        let place = self.place(target);
        let v = self.value(value, place.as_ref().map(|p| p.1));
        let (place, ty) = place?;
        if !self.writable(&place) {
            return None;
        }
        let v = v?;
        self.same(v.ty?, ty, value.span)?;
        let v = self.own(v)?;
        Some(TStmt::Store {
            place: Box::new(place),
            value: v,
            hoisted: Vec::new(),
        })
    }

    /// `posto op= valore`, come `posto = posto op valore`. Gli indici si calcolano
    /// una volta sola.
    fn compound(&mut self, target: &Expr, op: (BinOp, Span), value: &Expr) -> Option<TStmt> {
        if let ExprKind::Var(name) = &target.kind {
            let v = self.expr(value);
            let (idx, ty) = self.var_target(name)?;
            let read = TExpr {
                kind: TKind::Var(idx),
                ty: Some(ty),
                pos: name.span.start,
                end: name.span.end,
            };
            let v = self.apply(read, op, v?, value.span)?;
            return Some(TStmt::Assign {
                var: idx,
                value: v,
                span: name.span,
            });
        }
        let place = self.place(target);
        let v = self.expr(value);
        let (mut place, ty) = place?;
        if !self.writable(&place) {
            return None;
        }
        self.hoist(&mut place);
        let read = TExpr {
            kind: TKind::Place(Box::new(copy_place(&place))),
            ty: Some(ty),
            pos: place.pos,
            end: place.end,
        };
        let v = self.apply(read, op, v?, value.span)?;
        Some(TStmt::Store {
            place: Box::new(place),
            value: v,
            hoisted: std::mem::take(&mut self.before),
        })
    }

    /// Un conto su letterali e variabili si può ripetere: il valore non le cambia
    /// e la seconda volta non va in trap, e così il ciclo vettoriale riconosce
    /// l'indice. Ogni altro indice si salva in una variabile nascosta.
    fn hoist(&mut self, place: &mut Place) {
        self.before.clear();
        let repeatable = place.steps.iter().all(|s| match &s.kind {
            StepKind::Index(i) => again(i).is_some(),
            _ => true,
        });
        if repeatable {
            return;
        }
        // Se uno va nascosto, con lui quelli che lo precedono: l'ordine è da sinistra.
        for step in &mut place.steps {
            let StepKind::Index(index) = &mut step.kind else {
                continue;
            };
            if matches!(index.kind, TKind::Int(_) | TKind::Var(_)) {
                continue;
            }
            let k = self.before.len();
            let hidden = match self.scratch.get(k) {
                Some(&v) => v,
                None => {
                    let v = self.hidden(I64);
                    self.scratch.push(v);
                    v
                }
            };
            let var = Box::new(TExpr {
                kind: TKind::Var(hidden),
                ty: Some(I64),
                pos: index.pos,
                end: index.end,
            });
            let value = std::mem::replace(index, var);
            self.before.push((hidden, *value));
        }
    }

    /// `target op value`, con gli stessi tipi ammessi dell'operatore.
    fn apply(
        &mut self,
        target: TExpr,
        (op, span): (BinOp, Span),
        value: TExpr,
        at: Span,
    ) -> Option<TExpr> {
        let ty = self.binary(op, span, target.ty?, value.ty?, at)?;
        let (pos, end) = (target.pos, value.end);
        // `s += a + b` accoda i due pezzi, come `s = s + a + b`.
        let rest = match value.kind {
            TKind::Chain(first, mut rest)
                if ty == Type::Str && rest.iter().all(|r| r.0 == BinOp::Add) =>
            {
                rest.insert(0, (op, span.start, *first));
                rest
            }
            kind => vec![(op, span.start, TExpr { kind, ..value })],
        };
        Some(TExpr {
            kind: TKind::Chain(Box::new(target), rest),
            ty: Some(ty),
            pos,
            end,
        })
    }

    fn for_each(
        &mut self,
        index: Option<&Ident>,
        name: &Ident,
        source: &Expr,
        body: &Block,
    ) -> Option<TStmt> {
        /// Ciò che il ciclo percorre.
        struct Walked {
            source: usize,
            item: Type,
            init: Option<TExpr>,
            owns: bool,
            /// La variabile da cui `x` è presa in prestito.
            root: usize,
        }
        let walked = match &bare(source).kind {
            ExprKind::Var(n) => self.lookup(n).and_then(|idx| {
                let item = self.item(self.vars[idx].ty?, source.span)?;
                Some(Walked {
                    source: idx,
                    item,
                    init: None,
                    owns: false,
                    root: idx,
                })
            }),
            _ => self.expr(source).and_then(|v| {
                let ty = v.ty?;
                let item = self.item(ty, source.span)?;
                // Un posto si presta; un valore senza nome è del ciclo.
                let lent = match &v.kind {
                    TKind::Place(p) => p.var(),
                    _ => None,
                };
                let hidden = self.hidden(ty);
                Some(Walked {
                    source: hidden,
                    item,
                    init: Some(v),
                    owns: lent.is_none(),
                    root: lent.unwrap_or(hidden),
                })
            }),
        };
        let mark = self.scope.len();
        // La posizione non si assegna, come la variabile di `for i in a..b`; `_` la salta.
        let index = index
            .filter(|i| i.name != "_")
            .map(|i| self.declare(i, Some(I64), VarKind::ForVar));
        let item = walked.as_ref().map(|w| w.item);
        let var = if name.name == "_" {
            self.hidden(item.unwrap_or(I64))
        } else {
            self.declare(name, item, VarKind::Each)
        };
        self.vars[var].source = walked.as_ref().map(|w| w.root);
        let lock = self.walked.len();
        self.walked.extend(walked.as_ref().map(|w| w.root));
        self.loops += 1;
        let (body, _) = self.block(body);
        self.loops -= 1;
        self.walked.truncate(lock);
        self.close_scope(mark);
        walked.map(|w| {
            TStmt::ForEach(Box::new(TForEach {
                index,
                var,
                source: w.source,
                init: w.init,
                owns: w.owns,
                body,
                pos: source.span.start,
            }))
        })
    }

    /// Il tipo di ciò che `for x in` prende da un valore di tipo `ty`.
    fn item(&mut self, ty: Type, span: Span) -> Option<Type> {
        match ty {
            Type::Array(id) => Some(self.types.elem(id)),
            Type::Str => Some(I64),
            Type::Scalar(_) | Type::Struct(_) => {
                let msg = format!("`for ... in` cannot loop over `{}`", self.type_name(ty));
                self.err_help("E0401", span, msg, "it needs an array, a `str` or `a..b`");
                None
            }
        }
    }

    fn call_stmt(&mut self, e: &Expr) -> Option<TStmt> {
        // `try f()`: esce se fallisce, e un valore va usato.
        if let ExprKind::Try(inner) = &e.kind {
            let t = self.try_expr(inner, e.span)?;
            if t.ty.is_some() {
                self.err_help(
                    "E0405",
                    e.span,
                    "the value of `try` must be used",
                    "assign it with `let`",
                );
                return None;
            }
            return Some(TStmt::Call(t));
        }
        let ExprKind::Call(name, args) = &e.kind else {
            self.expr(e);
            return None;
        };
        let t = self.call(name, args, e.span)?;
        // Di `pop` il valore si può scartare.
        let pop = matches!(t.kind, TKind::Builtin(Builtin::Pop, _));
        if t.ty.is_some() && !pop {
            let fails =
                t.ty.is_some_and(|t| matches!(self.wrapper(t), Some((Wrap::Result, _))));
            let help = if fails {
                format!(
                    "`{0}` can fail: use `try {0}(...)` or `{0}(...) else err {{ ... }}`",
                    name.name
                )
            } else {
                "assign it with `let`".to_string()
            };
            self.err_help(
                "E0405",
                e.span,
                format!("the value returned by `{}` must be used", name.name),
                help,
            );
            return None;
        }
        Some(TStmt::Call(t))
    }

    fn ret_stmt(&mut self, span: Span, value: Option<&Expr>) -> Option<TStmt> {
        if !self.pars.is_empty() {
            self.err("E0605", span, "`return` is not allowed in a `par for`");
            return None;
        }
        let Some(e) = value else {
            let unit = self
                .ret
                .filter(|&t| self.wrapper(t) == Some((Wrap::Result, None)));
            if let Some(ret) = unit {
                return Some(self.succeed(ret, span));
            }
            if self.ret.is_some() {
                self.err("E0604", span, "`return` without a value");
                return None;
            }
            return Some(TStmt::Return(None));
        };
        let t = self.value(e, self.ret)?;
        let Some(want) = self.ret else {
            self.err("E0604", e.span, "this function does not return a value");
            return None;
        };
        self.same(t.ty?, want, e.span)?;
        let t = self.own(t)?;
        Some(TStmt::Return(Some(t)))
    }

    fn same(&mut self, got: Type, want: Type, span: Span) -> Option<()> {
        if got == want {
            return Some(());
        }
        if self.wrapper(got).is_some_and(|w| w.1 == Some(want)) {
            self.not_unwrapped(got, span);
            return None;
        }
        let help = match (got, want) {
            (I64, F64) => Some("convert with `to_f64(...)`"),
            (F64, I64) => Some("convert with `to_i64(...)`"),
            _ => None,
        };
        let mut d = Diag::new(
            "E0401",
            span,
            format!(
                "wrong type: expected `{}`, found `{}`",
                self.type_name(want),
                self.type_name(got)
            ),
        );
        d.help = help.map(String::from);
        self.errs.push(d);
        None
    }

    /// Un'espressione con un valore di qualsiasi tipo.
    fn expr(&mut self, e: &Expr) -> Option<TExpr> {
        let (pos, end) = (e.span.start, e.span.end);
        let t = |kind, ty| {
            Some(TExpr {
                kind,
                ty: Some(ty),
                pos,
                end,
            })
        };
        match &e.kind {
            ExprKind::Int(v) => t(TKind::Int(*v), I64),
            ExprKind::Float(v) => t(TKind::Float(*v), F64),
            ExprKind::Bool(v) => t(TKind::Bool(*v), BOOL),
            ExprKind::Str(v) => t(TKind::Str(v.clone()), Type::Str),
            ExprKind::Var(name) if name.name == "none" && !self.visible.contains_key("none") => {
                self.err_help(
                    "E0409",
                    e.span,
                    "the type of `none` is not known here",
                    "write the type: `var x: T? = none`",
                );
                None
            }
            ExprKind::Var(name) => {
                let idx = self.lookup(name)?;
                let ty = self.vars[idx].ty?;
                t(TKind::Var(idx), ty)
            }
            // `Nome.caso` senza parentesi: un caso senza campi.
            ExprKind::Field(of, case) if matches!(&of.kind, ExprKind::Var(n) if self.enum_named(&n.name).is_some()) =>
            {
                let ExprKind::Var(name) = &of.kind else {
                    unreachable!("appena visto")
                };
                self.variant(name, case, &[], e.span)
            }
            ExprKind::Variant(name, case, values) => self.variant(name, case, values, e.span),
            ExprKind::Else(value, other) => self.or_else(value, other, e.span),
            ExprKind::Try(value) => {
                let t = self.try_expr(value, e.span)?;
                if t.ty.is_none() {
                    self.err("E0404", e.span, "this call does not give a value");
                    return None;
                }
                Some(t)
            }
            ExprKind::ElseExit(_, _, keyword) => {
                self.err_help(
                    "E0201",
                    *keyword,
                    "`else` with an exit goes after `let`, `var`, `=` or `return`",
                    "save the value first with `let`",
                );
                None
            }
            ExprKind::Match(m) => {
                self.err_help(
                    "E0201",
                    m.keyword,
                    "`match` is a value only to the right of `let`, `var`, `=` and `return`",
                    "save it first with `let`",
                );
                None
            }
            ExprKind::Index(..) | ExprKind::Field(..) => {
                let (place, ty) = self.place(e)?;
                t(TKind::Place(Box::new(place)), ty)
            }
            ExprKind::Build(name, fields) => self.build(name, fields, e.span),
            ExprKind::Call(name, args) => {
                let c = self.call(name, args, e.span)?;
                if c.ty.is_none() {
                    self.err(
                        "E0404",
                        e.span,
                        format!("`{}` does not return a value", name.name),
                    );
                    return None;
                }
                Some(c)
            }
            ExprKind::Paren(inner) => self.expr(inner),
            ExprKind::Array(items) => self.literal(items, None, e.span),
            ExprKind::Neg(inner) => {
                let v = self.expr(inner)?;
                let ty = v.ty?;
                if ty != I64 && ty != F64 {
                    self.err("E0403", e.span, "`-` richiede `i64` o `f64`");
                    return None;
                }
                t(TKind::Neg(Box::new(v)), ty)
            }
            ExprKind::Not(inner) => {
                let v = self.expect(inner, BOOL)?;
                t(TKind::Not(Box::new(v)), BOOL)
            }
            // `x == none` e `x != none`.
            ExprKind::Chain(first, rest)
                if matches!(rest.as_slice(), [(BinOp::Eq | BinOp::Ne, _, other)]
                    if is_none(other) || is_none(first))
                    && !self.visible.contains_key("none") =>
            {
                let (op, _, other) = &rest[0];
                let value = if is_none(other) { first } else { other };
                self.is_none_test(value, *op == BinOp::Ne, e.span)
            }
            ExprKind::Chain(first, rest) => {
                // Con un `T?` non si fanno conti: prima si estrae il valore.
                let left = first.span;
                let first = self.expr(first);
                if let Some(t) = first.as_ref().and_then(|f| f.ty) {
                    if self.not_unwrapped(t, left) {
                        return None;
                    }
                }
                let mut acc = first.as_ref().and_then(|f| f.ty);
                let mut out = Vec::with_capacity(rest.len());
                for (op, span, rhs) in rest {
                    let r = self.expr(rhs);
                    let rty = r.as_ref().and_then(|r| r.ty);
                    if let Some(t) = rty {
                        if self.not_unwrapped(t, rhs.span) {
                            return None;
                        }
                    }
                    acc = match (acc, rty) {
                        (Some(a), Some(b)) => self.binary(*op, *span, a, b, rhs.span),
                        _ => None,
                    };
                    out.extend(r.map(|r| (*op, span.start, r)));
                }
                t(TKind::Chain(Box::new(first?), out), acc?)
            }
        }
    }

    /// `[a, b, c]`. Il tipo degli elementi viene da `known`, cioè da un fratello
    /// del letterale che lo contiene, o dal primo elemento da cui si ricava.
    fn literal(&mut self, items: &[Expr], known: Option<Type>, span: Span) -> Option<TExpr> {
        let mut first = None;
        let elem = match known {
            Some(t) => t,
            None => {
                let Some(k) = items.iter().position(can_infer) else {
                    self.unknown_empty(span);
                    return None;
                };
                let v = self.expr(&items[k])?;
                let t = v.ty?;
                first = Some((k, v));
                t
            }
        };
        let mut out = Vec::with_capacity(items.len());
        for (i, item) in items.iter().enumerate() {
            let v = match first.take() {
                Some((k, v)) if k == i => v,
                other => {
                    first = other;
                    self.item_value(item, elem)?
                }
            };
            self.same(v.ty?, elem, item.span)?;
            out.push(self.own(v)?);
        }
        Some(TExpr {
            kind: TKind::Array(out),
            ty: Some(self.types.array_of(elem)),
            pos: span.start,
            end: span.end,
        })
    }

    /// Un elemento di un letterale il cui tipo è già noto.
    fn item_value(&mut self, item: &Expr, elem: Type) -> Option<TExpr> {
        match (&bare(item).kind, elem) {
            (ExprKind::Array(items), Type::Array(id)) if !items.is_empty() => {
                let inner = self.types.elem(id);
                self.literal(items, Some(inner), item.span)
            }
            _ => self.value(item, Some(elem)),
        }
    }

    fn binary(&mut self, op: BinOp, span: Span, a: Type, b: Type, rhs: Span) -> Option<Type> {
        use BinOp::*;
        if matches!(a, Type::Array(_)) || matches!(b, Type::Array(_)) {
            self.err_help(
                "E0504",
                span,
                "an array cannot be used with operators",
                "compare or add the elements one by one",
            );
            return None;
        }
        let number = a == I64 || a == F64;
        let text = a == Type::Str;
        let (ok, result) = match op {
            And | Or => (a == BOOL, BOOL),
            Eq | Ne => (number || text || a == BOOL || self.plain_enum(a), BOOL),
            Lt | Le | Gt | Ge => (number || text, BOOL),
            Add => (number || text, a),
            Sub | Mul | Div => (number, a),
            Rem => (a == I64, a),
        };
        if !ok {
            let msg = format!("invalid operator for `{}`", self.type_name(a));
            self.err("E0403", span, msg);
            return None;
        }
        self.same(b, a, rhs)?;
        Some(result)
    }

    /// Vero per un `enum` senza campi: di lui conta solo l'etichetta.
    fn plain_enum(&self, t: Type) -> bool {
        matches!(t, Type::Struct(s) if !self.structs[s].cases.is_empty()
            && self.structs[s].cases.iter().all(|c| c.fields.is_empty()))
    }

    fn expect(&mut self, e: &Expr, want: Type) -> Option<TExpr> {
        let t = self.value(e, Some(want))?;
        self.same(t.ty?, want, e.span)?;
        Some(t)
    }

    fn build(&mut self, name: &Ident, fields: &[(Ident, Expr)], span: Span) -> Option<TExpr> {
        let n = &name.name;
        let Some(&s) = self.struct_names.get(n) else {
            for (_, e) in fields {
                if !is_empty_literal(e) {
                    self.expr(e);
                }
            }
            self.err("E0307", name.span, format!("`{n}` is not a struct"));
            return None;
        };
        if !self.structs[s].cases.is_empty() {
            let help = format!("write `{n}.case(value, ...)`");
            let msg = format!("`{n}` is an `enum`: build it with the name of a case");
            self.err_help("E0408", name.span, msg, help);
            return None;
        }
        // I valori si controllano sempre, anche se i nomi dei campi sono sbagliati.
        let values: Vec<Option<TExpr>> = fields
            .iter()
            .map(|(field, e)| {
                // Una struct fallita può avere moltissimi campi: non si cercano.
                let optional = !self.structs[s].broken
                    && self.structs[s]
                        .fields
                        .iter()
                        .find(|f| f.0 == field.name)
                        .is_some_and(|f| self.wrapper(f.1).is_some());
                if !is_empty_literal(e) && !optional {
                    return self.expr(e);
                }
                // Il tipo del campo serve solo a `[]`; una struct fallita può
                // averne moltissimi e non si cerca.
                if self.structs[s].broken {
                    return None;
                }
                let want = self.structs[s]
                    .fields
                    .iter()
                    .find(|f| f.0 == field.name)
                    .map(|f| f.1)?;
                self.value(e, Some(want))
            })
            .collect();
        if self.structs[s].broken {
            return None;
        }
        let mut seen = HashSet::new();
        let mut ok = true;
        for (field, _) in fields {
            if !self.structs[s].fields.iter().any(|f| f.0 == field.name) {
                let msg = format!("`{n}` has no field `{}`", field.name);
                self.err("E0308", field.span, msg);
                ok = false;
            } else if !seen.insert(field.name.as_str()) {
                let msg = format!("duplicate field `{}`", field.name);
                self.err("E0309", field.span, msg);
                ok = false;
            }
        }
        if !ok {
            return None;
        }
        let declared = &self.structs[s].fields;
        if declared.len() != fields.len()
            || declared.iter().zip(fields).any(|(d, f)| d.0 != f.0.name)
        {
            let list: Vec<&str> = declared.iter().map(|f| f.0.as_str()).collect();
            let help = format!("write all the fields in this order: {}", list.join(", "));
            let msg = format!("fields of `{n}` missing or out of order");
            self.err_help("E0408", name.span, msg, help);
            return None;
        }
        let types: Vec<Type> = declared.iter().map(|f| f.1).collect();
        let mut out = Vec::with_capacity(types.len());
        for ((value, want), (_, e)) in values.into_iter().zip(types).zip(fields) {
            let value = value?;
            self.same(value.ty?, want, e.span)?;
            out.push(self.own(value)?);
        }
        Some(TExpr {
            kind: TKind::Build(out),
            ty: Some(Type::Struct(s)),
            pos: span.start,
            end: span.end,
        })
    }

    /// Il posto scritto da `mut e`, con il suo tipo. Non controlla se si può modificare.
    fn mut_place(&mut self, e: &Expr) -> Option<(Place, Type)> {
        let ExprKind::Var(name) = &e.kind else {
            return self.place(e);
        };
        let idx = self.lookup(name)?;
        let ty = self.vars[idx].ty?;
        let place = Place {
            root: Root::Var(idx),
            steps: Vec::new(),
            pos: name.span.start,
            end: name.span.end,
        };
        Some((place, ty))
    }

    /// Vero se i valori di `place` si possono cambiare passandolo con `mut`.
    fn mutable(&mut self, place: &Place) -> bool {
        let (var, span) = Self::root_name(place);
        let n = self.vars[var].name.clone();
        if ends_in_byte(place) {
            let msg = format!("`{n}` contains a `str`, which is immutable");
            self.err("E0502", span, msg);
            return false;
        }
        if self.outside_write(var, span) {
            return false;
        }
        let ok = matches!(
            self.vars[var].kind,
            VarKind::Var | VarKind::MutParam | VarKind::OwnParam | VarKind::Part
        );
        if !ok {
            self.not_mutable(var, span);
        }
        ok
    }

    /// Come rendere modificabile il valore di un nome di ramo.
    fn copy_of_arm(&self, var: usize) -> String {
        let n = &self.vars[var].name;
        let new = self.unused_name(n);
        format!("it is a name of an arm: copy it with another name, `var {new} = copy({n})`")
    }

    /// E0507, con il modo giusto di rendere modificabile `var`.
    fn not_mutable(&mut self, var: usize, span: Span) {
        let n = self.vars[var].name.clone();
        let help = match self.vars[var].kind {
            _ if self.arm_names.contains(&var) => self.copy_of_arm(var),
            VarKind::Borrow | VarKind::Each => {
                let mut root = var;
                while let Some(source) = self.vars[root].source.filter(|&s| s != root) {
                    root = source;
                }
                match self.vars[root].name.as_str() {
                    "" => format!("make a copy with `var x = copy({n})`"),
                    r if r == n => format!("make a copy with `var x = copy({n})`"),
                    r => format!("make a copy with `var x = copy({n})`, or change `{r}`"),
                }
            }
            VarKind::Param => {
                let t = self.vars[var]
                    .ty
                    .map_or_else(String::new, |t| self.type_name(t));
                format!("declare the parameter `{n}: mut {t}`")
            }
            _ => format!("declare it with `var {n} = ...`"),
        };
        self.err_help("E0507", span, format!("`{n}` cannot be changed"), help);
    }

    fn mut_expr(place: Place, ty: Type) -> TExpr {
        let (pos, end) = (place.pos, place.end);
        TExpr {
            kind: TKind::Mut(Box::new(place)),
            ty: Some(ty),
            pos,
            end,
        }
    }

    /// Argomento di un parametro `mut`: di tipo `want` se è di una funzione,
    /// altrimenti un array qualsiasi.
    fn mut_arg(&mut self, a: &Arg, want: Option<Type>) -> Option<TExpr> {
        let (e, place, ty) = match a {
            Arg::Mut(e) => {
                let (place, ty) = self.mut_place(e)?;
                (e, Some(place), ty)
            }
            Arg::Expr(e) => {
                let ty = self.value(e, want)?.ty?;
                (e, None, ty)
            }
        };
        // Prima il tipo, poi `mut`.
        match want {
            Some(want) => self.same(ty, want, e.span)?,
            None if !matches!(ty, Type::Array(_)) => {
                let msg = format!("`{}` is not an array", self.text(e.span));
                self.err("E0401", e.span, msg);
                return None;
            }
            None => {}
        }
        let Some(place) = place else {
            let help = format!("write `mut {}`", self.text(e.span));
            self.err_help("E0505", e.span, "the parameter is `mut`", help);
            return None;
        };
        self.mutable(&place).then(|| Self::mut_expr(place, ty))
    }

    /// Un argomento che non è `mut`.
    fn plain_arg(&mut self, a: &Arg, want: Option<Type>) -> Option<TExpr> {
        match a {
            Arg::Expr(e) => self.value(e, want),
            Arg::Mut(e) => {
                let help = format!("remove `mut` before `{}`", self.text(e.span));
                self.err_help("E0505", e.span, "the parameter is not `mut`", help);
                None
            }
        }
    }

    fn arity(&mut self, name: &Ident, args: &[Arg], n: usize) -> Option<()> {
        if args.len() == n {
            return Some(());
        }
        self.err(
            "E0402",
            name.span,
            format!("`{}` takes {n} arguments, got {}", name.name, args.len()),
        );
        None
    }

    fn call(&mut self, name: &Ident, args: &[Arg], span: Span) -> Option<TExpr> {
        if let Some(b) = builtin(&name.name) {
            return self.builtin_call(b, name, args, span);
        }
        let Some(&f) = self.names.get(&name.name) else {
            if self.enum_named(&name.name).is_some() {
                self.err_help(
                    "E0408",
                    name.span,
                    format!(
                        "`{}` is an `enum`: the name of the case is missing",
                        name.name
                    ),
                    format!("write `{}.case(value, ...)`", name.name),
                );
            } else if self.struct_names.contains_key(&name.name) {
                self.err_help(
                    "E0408",
                    name.span,
                    format!(
                        "`{}` is a struct: the names of the fields are missing",
                        name.name
                    ),
                    format!("write `{}(field: value, ...)`", name.name),
                );
            } else if self.visible.contains_key(&name.name) {
                self.err(
                    "E0304",
                    name.span,
                    format!("`{}` is not a function", name.name),
                );
            } else if name.name.contains('.') {
                // Un nome che il modulo non ha.
                let msg = format!("unknown name `{}`", name.name);
                self.err("E0301", name.span, msg);
            } else {
                self.err(
                    "E0303",
                    name.span,
                    format!("unknown function `{}`", name.name),
                );
            }
            return None;
        };
        let n = self.sigs[f].params.len();
        self.arity(name, args, n)?;
        let ret = self.sigs[f].ret;
        self.calls[self.current].callees.push(f);
        if !self.pars.is_empty() {
            self.par_calls.push((name.span, f));
        }
        let mut out = Vec::with_capacity(n);
        for (i, a) in args.iter().enumerate() {
            let (ty, mutable, own) = self.sigs[f].params[i];
            let Some(ty) = ty else { continue };
            let t = if mutable {
                let t = self.mut_arg(a, Some(ty));
                if let Some(TKind::Mut(place)) = t.as_ref().map(|t| &t.kind) {
                    if let Some(var) = place.var() {
                        if self.vars[var].kind == VarKind::Part && place.steps.is_empty() {
                            let part = self.vars[var].name.clone();
                            self.part_calls.push((place.span(), part, f, i));
                        }
                    }
                }
                t
            } else if own {
                self.arg_of(a, ty).and_then(|v| self.own(v))
            } else {
                self.arg_of(a, ty)
            };
            out.extend(t);
        }
        // Un tipo di ritorno sconosciuto è già segnalato: niente errori a cascata.
        let ret = match ret {
            Some(None) => return None,
            r => r.flatten(),
        };
        (out.len() == n).then_some(TExpr {
            kind: TKind::Call(f, out),
            ty: ret,
            pos: name.span.start,
            end: span.end,
        })
    }

    fn builtin_call(
        &mut self,
        b: Builtin,
        name: &Ident,
        args: &[Arg],
        span: Span,
    ) -> Option<TExpr> {
        let n = match b {
            Builtin::ReadInput => 0,
            Builtin::Array | Builtin::Push => 2,
            Builtin::Split | Builtin::IndexOf | Builtin::Min | Builtin::Max => 2,
            Builtin::StartsWith | Builtin::EndsWith | Builtin::Join | Builtin::AllIn => 2,
            Builtin::BitAnd | Builtin::BitOr | Builtin::BitXor => 2,
            Builtin::Shl | Builtin::Shr | Builtin::WrappingAdd | Builtin::WrappingMul => 2,
            Builtin::Slice | Builtin::Swap => 3,
            Builtin::Print => args.len().max(1),
            _ => 1,
        };
        self.arity(name, args, n)?;
        let (out, ty) = match b {
            Builtin::Print => {
                self.io("print", name.span);
                let mut values = Vec::with_capacity(args.len());
                for a in args {
                    let v = self.plain_arg(a, None)?;
                    let ty = v.ty?;
                    if self.not_unwrapped(ty, a.span()) {
                        return None;
                    }
                    if matches!(ty, Type::Struct(_) | Type::Array(_)) {
                        let msg = format!("`print` does not accept `{}`", self.type_name(ty));
                        let help = if matches!(ty, Type::Struct(s) if !self.structs[s].cases.is_empty())
                        {
                            "choose what to print with `match`"
                        } else if matches!(ty, Type::Struct(_)) {
                            "print the fields one by one"
                        } else {
                            "print the elements one by one"
                        };
                        let code = if matches!(ty, Type::Array(_)) {
                            "E0504"
                        } else {
                            "E0401"
                        };
                        self.err_help(code, a.span(), msg, help);
                        return None;
                    }
                    values.push(v);
                }
                (values, None)
            }
            Builtin::Split => {
                let s = self.arg_of(&args[0], Type::Str);
                let sep = self.arg_of(&args[1], Type::Str);
                (vec![s?, sep?], Some(self.types.array_of(Type::Str)))
            }
            Builtin::Sort => {
                let a = self.mut_arg(&args[0], None)?;
                let ty = a.ty?;
                let ordered = matches!(ty, Type::Array(id)
                    if matches!(self.types.elem(id), Type::Scalar(Scalar::I64 | Scalar::F64) | Type::Str));
                if !ordered {
                    let msg = format!("`sort` cannot sort `{}`", self.type_name(ty));
                    self.err("E0401", args[0].span(), msg);
                    return None;
                }
                (vec![a], None)
            }
            Builtin::Swap => {
                let a = self.mut_arg(&args[0], None);
                let i = self.arg_of(&args[1], I64);
                let j = self.arg_of(&args[2], I64);
                (vec![a?, i?, j?], None)
            }
            Builtin::IndexOf => {
                let a = self.plain_arg(&args[0], None)?;
                let want = match a.ty {
                    Some(Type::Str) => Type::Str,
                    Some(Type::Array(id)) => self.types.elem(id),
                    _ => {
                        let msg = format!("`{}` is not an array", self.text(args[0].span()));
                        self.err("E0401", args[0].span(), msg);
                        return None;
                    }
                };
                if matches!(want, Type::Struct(_) | Type::Array(_)) {
                    let msg = format!("`index_of` cannot search in `{}`", self.type_name(a.ty?));
                    self.err("E0401", args[0].span(), msg);
                    return None;
                }
                let v = self.arg_of(&args[1], want)?;
                (vec![a, v], Some(self.wrap_type(Wrap::Optional, Some(I64))))
            }
            Builtin::Array => {
                let len = self.plain_arg(&args[0], Some(I64));
                let v = self.plain_arg(&args[1], None)?;
                let elem = v.ty?;
                let len = len?;
                self.same(len.ty?, I64, args[0].span())?;
                let v = self.own(v)?;
                (vec![len, v], Some(self.types.array_of(elem)))
            }
            Builtin::Len => {
                let a = self.plain_arg(&args[0], None)?;
                if !matches!(a.ty?, Type::Array(_) | Type::Str) {
                    let msg = format!("`{}` is not an array", self.text(args[0].span()));
                    self.err("E0401", args[0].span(), msg);
                    return None;
                }
                (vec![a], Some(I64))
            }
            Builtin::Slice => {
                let s = self.arg_of(&args[0], Type::Str);
                let a = self.arg_of(&args[1], I64);
                let b = self.arg_of(&args[2], I64);
                (vec![s?, a?, b?], Some(Type::Str))
            }
            Builtin::ToStr => {
                let v = self.plain_arg(&args[0], None)?;
                if !matches!(v.ty?, Type::Scalar(_)) {
                    let msg = format!("`to_str` does not accept `{}`", self.type_name(v.ty?));
                    self.err("E0401", args[0].span(), msg);
                    return None;
                }
                (vec![v], Some(Type::Str))
            }
            Builtin::ParseI64 | Builtin::ParseF64 => {
                let number = if b == Builtin::ParseI64 { I64 } else { F64 };
                let text = self.arg_of(&args[0], Type::Str)?;
                (
                    vec![text],
                    Some(self.wrap_type(Wrap::Optional, Some(number))),
                )
            }
            Builtin::ReadInput => {
                self.io("read_input", name.span);
                (Vec::new(), Some(Type::Str))
            }
            Builtin::Push => {
                let a = self.grown(name, &args[0]);
                let elem = a.as_ref().and_then(|a| match a.ty {
                    Some(Type::Array(id)) => Some(self.types.elem(id)),
                    _ => None,
                });
                let v = self.plain_arg(&args[1], elem)?;
                let (a, elem) = (a?, elem?);
                self.same(v.ty?, elem, args[1].span())?;
                let v = self.own(v)?;
                (vec![a, v], None)
            }
            Builtin::Pop => {
                let a = self.grown(name, &args[0])?;
                let Some(Type::Array(id)) = a.ty else {
                    return None;
                };
                (vec![a], Some(self.types.elem(id)))
            }
            Builtin::Copy => {
                let a = self.plain_arg(&args[0], None)?;
                let ty = a.ty?;
                if !self.is_container(ty) {
                    let msg = format!(
                        "`copy` takes an array or a struct with arrays, not `{}`",
                        self.type_name(ty)
                    );
                    self.err_help(
                        "E0401",
                        args[0].span(),
                        msg,
                        "plain values are copied by themselves",
                    );
                    return None;
                }
                (vec![a], Some(ty))
            }
            Builtin::Panic => {
                let text = self.arg_of(&args[0], Type::Str)?;
                (vec![text], None)
            }
            // Non ha un nome nel sorgente: lo scrive `fail`.
            Builtin::Uncaught => unreachable!("non si chiama"),
            Builtin::Fields => {
                let s = self.arg_of(&args[0], Type::Str)?;
                (vec![s], Some(self.types.array_of(Type::Str)))
            }
            Builtin::Trim => {
                let s = self.arg_of(&args[0], Type::Str)?;
                (vec![s], Some(Type::Str))
            }
            Builtin::StartsWith | Builtin::EndsWith => {
                let s = self.arg_of(&args[0], Type::Str);
                let part = self.arg_of(&args[1], Type::Str);
                (vec![s?, part?], Some(BOOL))
            }
            Builtin::Chr => {
                let c = self.arg_of(&args[0], I64)?;
                (vec![c], Some(Type::Str))
            }
            Builtin::Join => {
                let a = self.plain_arg(&args[0], None)?;
                let ty = a.ty?;
                let simple = matches!(ty, Type::Array(id)
                    if matches!(self.types.elem(id), Type::Scalar(_) | Type::Str));
                if !simple {
                    let msg = format!(
                        "`join` takes an array of `str`, `i64`, `f64` or `bool`, not `{}`",
                        self.type_name(ty)
                    );
                    self.err("E0401", args[0].span(), msg);
                    return None;
                }
                let sep = self.arg_of(&args[1], Type::Str)?;
                (vec![a, sep], Some(Type::Str))
            }
            Builtin::AllIn => {
                let x = self.plain_arg(&args[0], None)?;
                let ty = x.ty?;
                if ty != Type::Str && ty != I64 {
                    let msg = format!(
                        "`all_in` examines a `str` or an `i64` byte, not `{}`",
                        self.type_name(ty)
                    );
                    self.err("E0401", args[0].span(), msg);
                    return None;
                }
                let mut values = vec![x];
                values.extend(self.byte_set(&args[1])?);
                (values, Some(BOOL))
            }
            Builtin::BitNot => (vec![self.arg_of(&args[0], I64)?], Some(I64)),
            Builtin::BitAnd
            | Builtin::BitOr
            | Builtin::BitXor
            | Builtin::Shl
            | Builtin::Shr
            | Builtin::WrappingAdd
            | Builtin::WrappingMul => {
                let a = self.arg_of(&args[0], I64);
                let b = self.arg_of(&args[1], I64);
                (vec![a?, b?], Some(I64))
            }
            Builtin::Sqrt => {
                let a = self.arg_of(&args[0], F64)?;
                (vec![a], Some(F64))
            }
            Builtin::Abs | Builtin::Min | Builtin::Max => {
                let a = self.plain_arg(&args[0], None)?;
                let ty = a.ty?;
                if !matches!(ty, I64 | F64) {
                    let msg = format!(
                        "`{}` takes an `i64` or an `f64`, not `{}`",
                        name.name,
                        self.type_name(ty)
                    );
                    self.err("E0401", args[0].span(), msg);
                    return None;
                }
                let mut values = vec![a];
                if b != Builtin::Abs {
                    values.push(self.arg_of(&args[1], ty)?);
                }
                (values, Some(ty))
            }
            Builtin::ToF64 | Builtin::ToI64 => {
                let (from, to) = if b == Builtin::ToF64 {
                    (I64, F64)
                } else {
                    (F64, I64)
                };
                let a = self.arg_of(&args[0], from)?;
                (vec![a], Some(to))
            }
        };
        Some(TExpr {
            kind: TKind::Builtin(b, out),
            ty,
            pos: name.span.start,
            end: span.end,
        })
    }

    /// L'insieme di `all_in`, scritto come `"A-Za-z0-9_"`: 256 bit in quattro
    /// parole. `-` vale come carattere se è il primo o l'ultimo.
    fn byte_set(&mut self, a: &Arg) -> Option<Vec<TExpr>> {
        let literal = match a {
            Arg::Expr(e) => match &bare(e).kind {
                ExprKind::Str(set) => Some(set.clone()),
                _ => None,
            },
            Arg::Mut(_) => None,
        };
        let span = a.span();
        let Some(set) = literal else {
            let help = "write the set in quotes, for example `\"A-Za-z0-9_\"`";
            self.err_help("E0401", span, "the set of `all_in` must be a literal", help);
            return None;
        };
        let mut words = [0u64; 4];
        let mut i = 0;
        while i < set.len() {
            let (from, to, next) = match set.get(i + 1..i + 3) {
                Some(&[b'-', to]) => (set[i], to, i + 3),
                _ => (set[i], set[i], i + 1),
            };
            if from > to {
                let msg = format!(
                    "reversed range in the set: `{}-{}`",
                    char::from(from),
                    char::from(to)
                );
                self.err("E0401", span, msg);
                return None;
            }
            for c in from..=to {
                words[usize::from(c >> 6)] |= 1 << (c & 63);
            }
            i = next;
        }
        let word = |w: u64| TExpr {
            kind: TKind::Int(w as i64),
            ty: Some(I64),
            pos: span.start,
            end: span.end,
        };
        Some(words.into_iter().map(word).collect())
    }

    /// `print` e `read_input` sono vietati nei `par for`, anche attraverso chiamate.
    fn io(&mut self, name: &'static str, span: Span) {
        self.calls[self.current].io.get_or_insert(name);
        if !self.pars.is_empty() {
            self.err_help(
                "E0510",
                span,
                format!("`{name}` is not allowed in a `par for`"),
                "read and write before or after the loop, through an array",
            );
        }
    }

    /// Un argomento non `mut` di tipo `want`.
    fn arg_of(&mut self, a: &Arg, want: Type) -> Option<TExpr> {
        let v = self.plain_arg(a, Some(want))?;
        self.same(v.ty?, want, a.span())?;
        Some(v)
    }

    /// Primo argomento di `push` e `pop`: un array che può crescere, con `mut`.
    fn grown(&mut self, op: &Ident, a: &Arg) -> Option<TExpr> {
        let op = &op.name;
        let e = match a {
            Arg::Mut(e) => e,
            Arg::Expr(e) => {
                self.expr(e)?;
                let text = self.text(e.span).to_string();
                if matches!(
                    bare(e).kind,
                    ExprKind::Var(_) | ExprKind::Index(..) | ExprKind::Field(..)
                ) {
                    let help = format!("write `{op}(mut {text}, ...)`");
                    self.err_help("E0505", e.span, format!("`{op}` changes the array"), help);
                } else {
                    self.err_help(
                        "E0504",
                        e.span,
                        format!("`{op}` needs a place: a name, a field or an element"),
                        format!("save it first: `var a = {text}`"),
                    );
                }
                return None;
            }
        };
        let (place, ty) = self.mut_place(e)?;
        if !matches!(ty, Type::Array(_)) {
            let msg = format!("`{}` is not an array", self.text(e.span));
            self.err("E0401", e.span, msg);
            return None;
        }
        let (var, span) = Self::root_name(&place);
        let n = self.vars[var].name.clone();
        if self.outside_write(var, span) {
            return None;
        }
        // Di una parte di `par for` cresce un elemento, non la parte.
        match self.vars[var].kind {
            VarKind::Var | VarKind::MutParam | VarKind::OwnParam => {}
            VarKind::Part if place.has_index() => {}
            VarKind::Part => {
                self.err_help(
                    "E0511",
                    span,
                    format!("`{op}` cannot grow `{n}`, which is the part of a `par for`"),
                    "collect the results and `push` them after the loop",
                );
                return None;
            }
            _ => {
                self.not_mutable(var, span);
                return None;
            }
        }
        Some(Self::mut_expr(place, ty))
    }
}

fn ends_in_byte(p: &Place) -> bool {
    matches!(
        p.steps.last(),
        Some(Step {
            kind: StepKind::Byte(_),
            ..
        })
    )
}

/// Una copia di un intero fatto solo di letterali, variabili e `+ - *`.
fn again(e: &TExpr) -> Option<TExpr> {
    let kind = match &e.kind {
        TKind::Int(v) => TKind::Int(*v),
        TKind::Var(v) => TKind::Var(*v),
        TKind::Chain(first, rest) => {
            let first = Box::new(again(first)?);
            let mut out = Vec::with_capacity(rest.len());
            for (op, pos, x) in rest {
                if !matches!(op, BinOp::Add | BinOp::Sub | BinOp::Mul) {
                    return None;
                }
                out.push((*op, *pos, again(x)?));
            }
            TKind::Chain(first, out)
        }
        _ => return None,
    };
    Some(TExpr {
        kind,
        ty: e.ty,
        pos: e.pos,
        end: e.end,
    })
}

/// Una copia di un posto in cui si scrive, i cui indici si possono ripetere.
fn copy_place(p: &Place) -> Place {
    Place {
        root: Root::Var(p.var().expect("un nome")),
        steps: p
            .steps
            .iter()
            .map(|s| Step {
                kind: match &s.kind {
                    StepKind::Index(i) => {
                        StepKind::Index(Box::new(again(i).expect("indice ripetibile")))
                    }
                    StepKind::Field(o) => StepKind::Field(*o),
                    StepKind::Byte(_) => unreachable!("in un byte non si scrive"),
                },
                ty: s.ty,
            })
            .collect(),
        pos: p.pos,
        end: p.end,
    }
}
