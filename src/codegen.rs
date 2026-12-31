//! Dall'albero tipizzato a Cranelift. Assume input già valido.

use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::atomic::{AtomicUsize, Ordering};

use cranelift::codegen::inline::{Inline, InlineCommand};
use cranelift::codegen::ir::{self, BlockArg, ExternalName, FuncRef, MemFlagsData};
use cranelift::codegen::isa::{CallConv, OwnedTargetIsa, TargetIsa};
use cranelift::prelude::*;
use cranelift_jit::{JITBuilder, JITModule};
use cranelift_module::{FuncId, Linkage, Module, ModuleReloc};

use crate::ast::{BinOp, Scalar};
use crate::check::Type;
use crate::check::*;
use crate::heap::{self, Desc};
use crate::image::Image;
use crate::native;
use crate::pe::Object;
use crate::runtime::*;
use crate::shared::runtime_symbols;
use crate::strings::*;

use constants::Constants;

#[path = "alias.rs"]
pub(crate) mod alias;
#[path = "bounds.rs"]
mod bounds;
#[path = "branch.rs"]
mod branch;
#[path = "constants.rs"]
mod constants;
#[path = "count.rs"]
mod count;
#[path = "forms.rs"]
mod forms;
#[path = "group.rs"]
mod group;
#[path = "grow.rs"]
mod grow;
#[path = "interval.rs"]
mod interval;
#[path = "line.rs"]
mod line;
#[path = "place.rs"]
mod place;
#[path = "range.rs"]
mod range;
#[path = "select.rs"]
mod select;
#[path = "short.rs"]
mod short;
#[path = "simd.rs"]
mod simd;
#[path = "slice.rs"]
mod slice;
#[path = "stacked.rs"]
mod stacked;
#[path = "view.rs"]
mod view;

const PTR: types::Type = types::I64;

const INLINE_ROUNDS: usize = 4;
/// Istruzioni CLIF massime di una funzione da integrare.
const INLINE_CALLEE: usize = 80;
/// Il chiamante resta sotto questa dimensione.
const INLINE_CALLER: usize = 1500;

/// Integra le chiamate usando sempre i corpi originali.
struct Inliner<'a> {
    /// Indice Cranelift della prima funzione del programma: le altre seguono in ordine.
    first: u32,
    bodies: &'a [ir::Function],
    /// Istruzioni ancora disponibili nel chiamante.
    left: usize,
}

impl Inline for Inliner<'_> {
    fn inline(
        &mut self,
        caller: &ir::Function,
        _: ir::Inst,
        _: ir::Opcode,
        callee: FuncRef,
        _: &[Value],
    ) -> InlineCommand<'_> {
        let ExternalName::User(name) = caller.dfg.ext_funcs[callee].name else {
            return InlineCommand::KeepCall;
        };
        let body = caller.params.user_named_funcs()[name]
            .index
            .checked_sub(self.first)
            .and_then(|i| self.bodies.get(i as usize));
        let Some(body) = body else {
            return InlineCommand::KeepCall;
        };
        let size = body.dfg.num_insts();
        if size > INLINE_CALLEE || size >= self.left {
            return InlineCommand::KeepCall;
        }
        self.left -= size;
        InlineCommand::Inline {
            callee: Cow::Borrowed(body),
            visit_callee: false,
        }
    }
}

/// Istruzioni CLIF per ogni thread di compilazione in più.
const INSTS_PER_THREAD: usize = 1000;
const MAX_COMPILE_THREADS: usize = 8;

/// Codice macchina di una funzione, da consegnare al modulo.
struct Compiled {
    index: usize,
    id: FuncId,
    alignment: u64,
    code: Vec<u8>,
    relocs: Vec<ModuleReloc>,
}

/// Ciò che i thread di compilazione condividono in sola lettura.
struct Unit<'a> {
    isa: &'a dyn TargetIsa,
    /// Tutte le funzioni da compilare; le prime sono quelle del programma.
    all: Vec<(FuncId, &'a ir::Function)>,
    /// Corpi originali che si possono integrare.
    bodies: &'a [ir::Function],
    first: u32,
    opt: bool,
}

impl Unit<'_> {
    /// Inlining e compilazione delle funzioni prese una alla volta dal contatore.
    fn work(&self, next: &AtomicUsize) -> Vec<Compiled> {
        let mut ctx = cranelift::codegen::Context::new();
        let mut out = Vec::new();
        loop {
            let index = next.fetch_add(1, Ordering::Relaxed);
            let Some(&(id, body)) = self.all.get(index) else {
                return out;
            };
            ctx.func = body.clone();
            for _ in 0..if self.opt { INLINE_ROUNDS } else { 0 } {
                let inliner = Inliner {
                    first: self.first,
                    bodies: self.bodies,
                    left: INLINE_CALLER.saturating_sub(ctx.func.dfg.num_insts()),
                };
                if !ctx.inline(inliner).expect("inlining") {
                    break;
                }
            }
            let alignment = ctx
                .compile(self.isa, &mut Default::default())
                .expect("funzione troppo grande o codice non valido")
                .buffer
                .min_alignment;
            let compiled = ctx.compiled_code().expect("codice compilato");
            let relocs = compiled
                .buffer
                .relocs()
                .iter()
                .map(|r| ModuleReloc::from_mach_reloc(r, &ctx.func, id))
                .collect();
            out.push(Compiled {
                index,
                id,
                alignment: u64::from(alignment),
                code: compiled.code_buffer().to_vec(),
                relocs,
            });
            ctx.clear();
        }
    }

    /// Compila tutto, con al massimo `max` thread; il risultato è in ordine di funzione.
    fn compile(&self, max: usize) -> Vec<Compiled> {
        let insts: usize = self.all.iter().map(|(_, f)| f.dfg.num_insts()).sum();
        let threads = (insts / INSTS_PER_THREAD).clamp(1, max);
        let next = AtomicUsize::new(0);
        let mut done = std::thread::scope(|s| {
            // Il thread corrente lavora anche lui: se un avvio fallisce si è solo in meno.
            let others: Vec<_> = (1..threads)
                .filter_map(|_| {
                    std::thread::Builder::new()
                        .stack_size(crate::STACK)
                        .spawn_scoped(s, || self.work(&next))
                        .ok()
                })
                .collect();
            let mut done = self.work(&next);
            for thread in others {
                // Un panic in un thread diventa quello del chiamante.
                match thread.join() {
                    Ok(part) => done.extend(part),
                    Err(panic) => std::panic::resume_unwind(panic),
                }
            }
            done
        });
        done.sort_by_key(|c| c.index);
        done
    }
}

/// Ciò che CLIF non dice e al traduttore per LLVM serve, per una funzione.
#[derive(Default)]
pub(crate) struct Hints {
    /// Valori `i64` che sono puntatori e non si ricavano dalle firme.
    pub(crate) ptr: HashSet<Value>,
    /// Somme e prodotti che non possono andare in overflow.
    pub(crate) nsw: HashSet<Value>,
    /// Risultati di `select` su condizioni che il processore non indovina.
    pub(crate) unpredictable: HashSet<Value>,
    /// Scope di alias: per indirizzo, gli insiemi aperti e dove si dichiarano.
    pub(crate) tags: HashMap<Value, alias::Tag>,
    pub(crate) sets: Vec<Vec<u32>>,
    pub(crate) decls: HashMap<ir::Inst, Vec<u32>>,
}

/// Ciò che la generazione dei corpi accumula.
struct Shared<'a> {
    /// Il codice va a LLVM: restano i controlli che con Cranelift non servono
    /// e si spengono le forme vettoriali scritte a mano.
    llvm: bool,
    hints: Hints,
    /// Scope di alias già numerati in questo programma.
    scopes: u32,
    /// Con l'ottimizzazione: inlining, cicli vettoriali e le altre scorciatoie.
    opt: bool,
    /// Con `--stats` si contano gli ingressi nei cicli vettoriali.
    count_simd: bool,
    /// Cicli già copiati da `group` e da `bounds` in questo programma: ognuno
    /// ha il suo tetto, così il secondo non toglie niente al primo.
    copies: usize,
    fast_copies: usize,
    /// Ciò che gli intervalli dicono di tutto il programma.
    known: interval::Known,
    /// Le funzioni con una versione senza controlli, per numero.
    twins: BTreeMap<usize, bounds::Twin>,
    /// Corpi dei `par for` ancora da generare.
    pending: Vec<Pending<'a>>,
    constants: Constants,
}

pub struct Jit {
    /// Referenziate dal codice: si liberano con lui.
    _constants: Constants,
    module: JITModule,
    entry: FuncId,
}

impl Jit {
    pub fn run(self) {
        let ptr = self.module.get_finalized_function(self.entry);
        // SAFETY: `entry` è definita qui sotto con la convenzione dell'host, senza
        // argomenti né ritorni, e il modulo resta vivo durante la chiamata.
        let f: extern "C" fn() = unsafe { std::mem::transmute(ptr) };
        f();
    }
}

#[derive(Clone, Copy)]
struct Runtime {
    trap: FuncId,
    alloc: FuncId,
    copy: FuncId,
    push: FuncId,
    free: FuncId,
    print_i64: FuncId,
    print_f64: FuncId,
    print_bool: FuncId,
    split: FuncId,
    par: FuncId,
    retain: FuncId,
    release: FuncId,
    concat: FuncId,
    append: FuncId,
    append_slice: FuncId,
    str_cmp: FuncId,
    slice: FuncId,
    str_of_i64: FuncId,
    str_of_f64: FuncId,
    str_of_bool: FuncId,
    parse_i64: FuncId,
    parse_f64: FuncId,
    read_input: FuncId,
    print_str: FuncId,
    count_simd: FuncId,
    count_true: FuncId,
    new: FuncId,
    split_str: FuncId,
    fields: FuncId,
    split_start: FuncId,
    fields_start: FuncId,
    split_next: FuncId,
    split_count: FuncId,
    fields_count: FuncId,
    fields_next: FuncId,
    fields_into: FuncId,
    fields_free: FuncId,
    trim: FuncId,
    starts_with: FuncId,
    ends_with: FuncId,
    chr: FuncId,
    join: FuncId,
    all_in: FuncId,
    find: FuncId,
    panic: FuncId,
    fail: FuncId,
    sort: FuncId,
    index_of: FuncId,
    print_many: FuncId,
    external: FuncId,
    math: FuncId,
    hash: FuncId,
    is_i64: FuncId,
    is_f64: FuncId,
}

fn leaf(l: Leaf) -> types::Type {
    match l {
        Leaf::Scalar(s) => clif(s),
        Leaf::Str | Leaf::Ptr(_) => PTR,
        Leaf::StrTail | Leaf::Len => types::I64,
    }
}

/// Le due parole di una `str`.
type Text = [Value; 2];

/// Posti della lista di `parts` in cui comincia una stringa.
fn str_leaves(structs: &[TStruct], t: Type) -> Vec<usize> {
    match t {
        Type::Str => vec![0],
        Type::Struct(i) => structs[i]
            .flat
            .iter()
            .enumerate()
            .filter(|(_, &l)| l == Leaf::Str)
            .map(|(i, _)| i)
            .collect(),
        Type::Scalar(_) | Type::Array(_) => Vec::new(),
    }
}

/// (posto del puntatore, tipo degli elementi) di ogni array nella lista di `parts`.
fn array_leaves(structs: &[TStruct], t: Type) -> Vec<(usize, u32)> {
    match t {
        Type::Array(id) => vec![(0, id)],
        Type::Struct(i) => structs[i]
            .flat
            .iter()
            .enumerate()
            .filter_map(|(i, &l)| match l {
                Leaf::Ptr(id) => Some((i, id)),
                _ => None,
            })
            .collect(),
        Type::Scalar(_) | Type::Str => Vec::new(),
    }
}

/// Il descrittore di un elemento di tipo `t`.
fn describe(structs: &[TStruct], t: Type) -> Desc {
    let bytes = |i: usize| i as u32 * 8;
    Desc {
        size: elem_size(structs, t),
        strs: str_leaves(structs, t).into_iter().map(bytes).collect(),
        arrays: array_leaves(structs, t)
            .into_iter()
            .map(|(i, id)| (bytes(i), id))
            .collect(),
    }
}

/// Vero se chi calcola l'espressione riceve un valore suo, da conservare o
/// rilasciare. Variabili, posti e letterali di testo sono in prestito.
fn is_owned(e: &TExpr) -> bool {
    !matches!(
        e.kind,
        TKind::Var(_) | TKind::Str(_) | TKind::Place(_) | TKind::Payload { take: false, .. }
    )
}

/// La lettura a destra e i pezzi da accodare.
type Appended<'e> = (&'e Place, &'e [(BinOp, u32, TExpr)]);

/// Se `place = value` è `posto = posto + a + b` su una `str`.
fn appended<'e>(place: &Place, value: &'e TExpr) -> Option<Appended<'e>> {
    let TKind::Chain(first, rest) = &value.kind else {
        return None;
    };
    let TKind::Place(read) = &first.kind else {
        return None;
    };
    let same_place = read.var() == place.var()
        && read.steps.len() == place.steps.len()
        && read
            .steps
            .iter()
            .zip(&place.steps)
            .all(|(a, b)| match (&a.kind, &b.kind) {
                (StepKind::Field(x), StepKind::Field(y)) => x == y,
                (StepKind::Index(x), StepKind::Index(y)) => simd::same(x, y),
                _ => false,
            });
    let adds = value.ty == Some(Type::Str) && rest.iter().all(|r| r.0 == BinOp::Add);
    (same_place && adds).then_some((read, rest.as_slice()))
}

fn clif(s: Scalar) -> types::Type {
    match s {
        Scalar::I64 => types::I64,
        Scalar::F64 => types::F64,
        Scalar::Bool => types::I8,
    }
}

/// Oltre questo numero di valori il ritorno passa da un puntatore nascosto:
/// Cranelift rifiuta molti ritorni diretti.
const MAX_RETURNS: usize = 4;

/// Vero se il corpo rifà un'operazione aritmetica della condizione.
fn recomputed(cond: &TExpr, body: &[TStmt]) -> bool {
    let mut conds = Vec::new();
    group::visit(cond, &mut |e| {
        if let TKind::Chain(_, rest) = &e.kind {
            let arithmetic = |op: &BinOp| {
                matches!(
                    op,
                    BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div | BinOp::Rem
                )
            };
            if rest.iter().all(|r| arithmetic(&r.0)) {
                conds.push(e);
            }
        }
    });
    let mut found = false;
    group::exprs(body, &mut |e| {
        found |= conds.iter().any(|c| select::same(c, e))
    });
    found
}

/// I valori che rappresentano un tipo: una struct è la lista piatta dei suoi campi,
/// un array la coppia (puntatore, lunghezza).
fn parts(structs: &[TStruct], t: Type) -> Vec<types::Type> {
    match t {
        Type::Scalar(s) => vec![clif(s)],
        Type::Str => vec![PTR, types::I64],
        Type::Struct(i) => structs[i].flat.iter().map(|&l| leaf(l)).collect(),
        Type::Array(_) => vec![PTR, types::I64],
    }
}

/// Per ogni valore di `parts`, se è un puntatore.
fn pointers(structs: &[TStruct], t: Type) -> Vec<bool> {
    match t {
        Type::Scalar(_) => vec![false],
        Type::Str => vec![false; 2],
        Type::Struct(i) => structs[i]
            .flat
            .iter()
            .map(|l| matches!(l, Leaf::Ptr(_)))
            .collect(),
        Type::Array(_) => vec![true, false],
    }
}

/// Byte di un elemento di array: un `bool` sciolto ne occupa uno, ogni valore otto.
fn elem_size(structs: &[TStruct], elem: Type) -> i64 {
    match elem {
        Type::Scalar(Scalar::Bool) => 1,
        _ => parts(structs, elem).len() as i64 * 8,
    }
}

/// I valori dei parametri `mut` che la funzione restituisce dopo il suo ritorno:
/// (parametro, posto nella lista di `parts`, tipo).
fn returned(structs: &[TStruct], f: &TFunc) -> Vec<(usize, usize, types::Type)> {
    let mut out = Vec::new();
    for (i, changed) in f.changed.iter().enumerate() {
        if changed.is_empty() {
            continue;
        }
        for (at, t) in parts(structs, f.locals[i]).into_iter().enumerate() {
            if changed.contains(at) {
                out.push((i, at, t));
            }
        }
    }
    out
}

/// Tutti i valori di ritorno: quelli di `ret`, poi quelli dei parametri `mut`.
fn results(structs: &[TStruct], f: &TFunc) -> Vec<types::Type> {
    let mut values = f.ret.map_or_else(Vec::new, |t| parts(structs, t));
    values.extend(returned(structs, f).into_iter().map(|r| r.2));
    values
}

/// Per ogni valore di `results`, se è un puntatore.
fn result_pointers(structs: &[TStruct], f: &TFunc) -> Vec<bool> {
    let mut out = f.ret.map_or_else(Vec::new, |t| pointers(structs, t));
    out.extend(
        returned(structs, f)
            .into_iter()
            .map(|(i, at, _)| pointers(structs, f.locals[i])[at]),
    );
    out
}

fn signature(structs: &[TStruct], f: &TFunc) -> Signature {
    let mut s = Signature::new(CallConv::Tail);
    for &t in &f.locals[..f.params] {
        s.params
            .extend(parts(structs, t).into_iter().map(AbiParam::new));
    }
    let values = results(structs, f);
    if values.len() > MAX_RETURNS {
        s.params.push(AbiParam::new(PTR));
    } else {
        s.returns.extend(values.into_iter().map(AbiParam::new));
    }
    s
}

/// Le impostazioni di Cranelift; `native` usa le istruzioni della CPU presente.
fn isa(native: bool, pic: bool) -> OwnedTargetIsa {
    let mut flags = settings::builder();
    for (k, v) in [
        ("opt_level", "speed"),
        ("enable_probestack", "true"),
        ("probestack_strategy", "inline"),
    ] {
        flags.set(k, v).expect("opzione di Cranelift");
    }
    if pic {
        flags.set("is_pic", "true").expect("opzione di Cranelift");
    }
    cranelift_native::builder_with_options(native)
        .expect("architettura non supportata")
        .finish(settings::Flags::new(flags))
        .expect("configurazione di Cranelift")
}

/// I descrittori dei tipi di elemento, nell'ordine dei loro numeri.
fn descriptors(p: &TProgram) -> Vec<Desc> {
    p.types
        .all()
        .iter()
        .map(|&t| describe(&p.structs, t))
        .collect()
}

/// Con `opt` falso non si fa inlining, né SIMD, né alcuna scorciatoia del codice
/// generato: è il riferimento dei test differenziali. La forma delle stringhe
/// corte è invece sempre la stessa. `single` compila solo sul thread corrente.
/// Il codice prodotto non dipende dal numero di thread.
pub fn compile(p: &TProgram, opt: bool, stats: bool, single: bool) -> Jit {
    let mut jb = JITBuilder::with_isa(isa(true, false), cranelift_module::default_libcall_names());
    for (name, address) in runtime_symbols() {
        jb.symbol(name, address);
    }
    let mut m = JITModule::new(jb);
    let constants = Constants::process(descriptors(p));
    let (entry, constants) = generate(&mut m, p, opt, stats, single, constants);
    m.finalize_definitions().expect("collegamento del codice");
    Jit {
        _constants: constants,
        module: m,
        entry,
    }
}

/// Il codice per un eseguibile: stesso generatore, ma solo istruzioni x86-64 di
/// base, che ogni PC ha, e nessun indirizzo di questo processo.
pub fn emit(p: &TProgram) -> Result<Object, String> {
    let mut m = Image::new(isa(false, true));
    let constants = Constants::module(&mut m);
    let (entry, _) = generate(&mut m, p, true, false, false, constants);
    m.object(entry, heap::encode(&descriptors(p)))
}

/// Dichiara e definisce nel modulo tutto il programma; ritorna il punto di ingresso.
fn generate(
    m: &mut dyn Module,
    p: &TProgram,
    opt: bool,
    stats: bool,
    single: bool,
    constants: Constants,
) -> (FuncId, Constants) {
    let Bodies {
        ids,
        bodies,
        extracted,
        constants,
        ..
    } = bodies(m, p, opt, stats, constants, false);
    let host = m.isa().default_call_conv();
    let mut fbc = FunctionBuilderContext::new();
    let mut ctx = m.make_context();
    let first = ids.first().map_or(0, |id| id.as_u32());
    // L'inliner trova la funzione chiamata per differenza: gli indici sono consecutivi.
    debug_assert!(ids.iter().zip(first..).all(|(id, n)| id.as_u32() == n));
    // I corpi dei `par for` integrano le chiamate ma non vengono mai integrati.
    let user = ids.iter().copied().zip(&bodies);
    let max = if single {
        1
    } else {
        std::thread::available_parallelism().map_or(1, |n| n.get().min(MAX_COMPILE_THREADS))
    };
    let unit = Unit {
        isa: m.isa(),
        all: user
            .chain(extracted.iter().map(|(id, f)| (*id, f)))
            .collect(),
        bodies: &bodies,
        first,
        opt,
    };
    for c in unit.compile(max) {
        m.define_function_bytes(c.id, c.alignment, &c.code, &c.relocs)
            .expect("definizione di funzione");
    }

    // Trampolino con la convenzione dell'host verso `main`, che usa `Tail`.
    let sig = Signature::new(host);
    let entry = m
        .declare_function("entry", Linkage::Local, &sig)
        .expect("dichiarazione del punto di ingresso");
    ctx.func.signature = sig;
    let mut b = FunctionBuilder::new(&mut ctx.func, &mut fbc);
    let block = b.create_block();
    b.switch_to_block(block);
    let main = m.declare_func_in_func(ids[p.main], b.func);
    b.ins().call(main, &[]);
    b.ins().return_(&[]);
    b.seal_all_blocks();
    b.finalize(m.target_config());
    m.define_function(entry, &mut ctx)
        .expect("punto di ingresso");
    m.clear_context(&mut ctx);
    (entry, constants)
}

struct Bodies {
    ids: Vec<FuncId>,
    bodies: Vec<ir::Function>,
    extracted: Vec<(FuncId, ir::Function)>,
    /// Prima quelle di `bodies`, poi quelle di `extracted`.
    hints: Vec<Hints>,
    constants: Constants,
}

/// Il CLIF di tutte le funzioni, prima di inlining e compilazione. `llvm` dice a
/// quale motore va.
fn bodies(
    m: &mut dyn Module,
    p: &TProgram,
    opt: bool,
    stats: bool,
    constants: Constants,
    llvm: bool,
) -> Bodies {
    let host = m.isa().default_call_conv();

    // Firme del runtime: parametri ed eventuale ritorno.
    let mut import = |name: &str, params: &[types::Type], ret: Option<types::Type>| {
        let mut s = Signature::new(host);
        s.params.extend(params.iter().map(|&t| AbiParam::new(t)));
        s.returns.extend(ret.map(AbiParam::new));
        m.declare_function(name, Linkage::Import, &s)
            .expect("import del runtime")
    };
    const I: types::Type = types::I64;
    const F: types::Type = types::F64;
    let rt = Runtime {
        trap: import("koli_trap", &[I; 2], None),
        alloc: import("koli_alloc", &[I, PTR, I, PTR, I], Some(PTR)),
        copy: import("koli_copy", &[PTR, I, PTR, I, I], Some(PTR)),
        push: import("koli_push", &[I; 5], Some(PTR)),
        free: import("koli_free", &[PTR, I, PTR, I], None),
        print_i64: import("koli_print_i64", &[I], None),
        print_f64: import("koli_print_f64", &[F], None),
        print_bool: import("koli_print_bool", &[I], None),
        split: import("koli_split", &[I; 5], Some(I)),
        par: import("koli_par", &[I; 3], None),
        // Una `str` passa come due parole; un ritorno `str` va nel puntatore in fondo.
        retain: import("koli_retain", &[I; 2], None),
        release: import("koli_release", &[I; 2], None),
        concat: import("koli_concat", &[PTR, I, I, PTR], None),
        append: import("koli_append", &[I, I, PTR, I, I, PTR], None),
        append_slice: import("koli_append_slice", &[I, I, I, I, I, I, I, PTR], None),
        str_cmp: import("koli_str_cmp", &[I; 4], Some(I)),
        slice: import("koli_slice", &[I, I, I, I, I, PTR], None),
        str_of_i64: import("koli_to_str_i64", &[I, I, PTR], None),
        str_of_f64: import("koli_to_str_f64", &[F, I, PTR], None),
        str_of_bool: import("koli_to_str_bool", &[I, I, PTR], None),
        parse_i64: import("koli_parse_i64", &[I; 3], Some(I)),
        parse_f64: import("koli_parse_f64", &[I, I, F], Some(F)),
        read_input: import("koli_read_input", &[I, PTR], None),
        print_str: import("koli_print_str", &[I; 2], None),
        count_simd: import("koli_count_simd", &[], None),
        count_true: import("koli_count_true", &[PTR, I], Some(I)),
        new: import("koli_new", &[I; 3], Some(PTR)),
        split_str: import("koli_str_split", &[I, I, I, I, PTR, I], Some(PTR)),
        fields: import("koli_fields", &[I, I, PTR, I], Some(PTR)),
        split_start: import("koli_split_start", &[I, I, I, I, I], Some(PTR)),
        fields_start: import("koli_fields_start", &[I, I, I], Some(PTR)),
        split_count: import("koli_split_count", &[I; 5], Some(I)),
        fields_count: import("koli_fields_count", &[I; 2], Some(I)),
        split_next: import("koli_split_next", &[PTR, I, I], Some(I)),
        fields_next: import("koli_fields_next", &[PTR, I, I], Some(I)),
        fields_into: import("koli_fields_into", &[I, I, PTR, PTR, I], Some(PTR)),
        fields_free: import("koli_fields_free", &[PTR, I, PTR], None),
        trim: import("koli_trim", &[I, I, I, PTR], None),
        starts_with: import("koli_starts_with", &[I; 4], Some(I)),
        ends_with: import("koli_ends_with", &[I; 4], Some(I)),
        chr: import("koli_chr", &[I, I, PTR], None),
        join: import("koli_join", &[PTR, I, I, I, I, I, PTR], None),
        all_in: import("koli_all_in", &[I; 6], Some(I)),
        find: import("koli_find", &[I; 4], Some(I)),
        panic: import("koli_panic", &[I; 3], None),
        fail: import("koli_fail", &[I; 2], None),
        sort: import("koli_sort", &[PTR, I, I], None),
        index_of: import("koli_index_of", &[PTR, I, I, I, I], Some(I)),
        print_many: import("koli_print_many", &[PTR, I], None),
        external: import("koli_extern", &[I, I, I, PTR, PTR, I], None),
        math: import("koli_math", &[I, F, F], Some(F)),
        hash: import("koli_hash", &[I; 3], Some(I)),
        is_i64: import("koli_is_i64", &[I; 2], Some(I)),
        is_f64: import("koli_is_f64", &[I; 2], Some(I)),
    };

    // I nomi interni sono indici: i nomi scelti dal programma non possono collidere col runtime.
    let ids: Vec<FuncId> = p
        .funcs
        .iter()
        .enumerate()
        .map(|(i, f)| {
            m.declare_function(&format!("f{i}"), Linkage::Local, &signature(&p.structs, f))
                .expect("dichiarazione di funzione")
        })
        .collect();
    let mut ids = ids;
    // Le gemelle seguono le funzioni, con indici consecutivi: così si integrano.
    let known = if opt {
        interval::analyze(p)
    } else {
        interval::Known::default()
    };
    let twins = if opt {
        bounds::twins(p, &known.ops)
    } else {
        BTreeMap::new()
    };
    for &i in twins.keys() {
        let signature = signature(&p.structs, &p.funcs[i]);
        ids.push(
            m.declare_function(&format!("t{i}"), Linkage::Local, &signature)
                .expect("dichiarazione di funzione"),
        );
    }

    let mut fbc = FunctionBuilderContext::new();
    let mut ctx = m.make_context();
    // Prima tutti i corpi, poi l'inlining. I corpi dei `par for` si accodano man mano.
    let mut bodies = Vec::with_capacity(ids.len());
    let mut shared = Shared {
        opt,
        llvm,
        hints: Hints::default(),
        scopes: 0,
        count_simd: stats,
        copies: 0,
        fast_copies: 0,
        known,
        twins,
        pending: Vec::new(),
        constants,
    };
    // Alla fine di `main` un eseguibile esce, e il sistema si riprende la memoria:
    // liberarla pezzo per pezzo è lavoro inutile. In `koli run` si fa, perché le
    // prove contano i blocchi rimasti.
    let leaves = matches!(shared.constants, Constants::Module { .. })
        && !p.funcs.iter().any(|f| calls(&f.body, p.main));
    let mut hints = Vec::new();
    let again: Vec<usize> = shared.twins.keys().copied().collect();
    // Prima le funzioni, poi le gemelle di alcune: come `ids`.
    let twins = again.iter().map(|&i| &p.funcs[i]);
    for (n, f) in p.funcs.iter().chain(twins).enumerate() {
        ctx.func.signature = signature(&p.structs, f);
        let mut g = Gen::new(&mut ctx.func, &mut fbc, m, rt, p, &ids, f, &mut shared);
        if let Some(i) = n.checked_sub(p.funcs.len()) {
            g.free = g.shared.twins[&again[i]].free.clone();
        }
        let mut params = g.b.block_params(g.entry).to_vec().into_iter();
        for v in g.vars.iter().take(f.params).flatten() {
            let value = params.next().expect("parametro");
            g.b.def_var(*v, value);
        }
        // Il puntatore nascosto per il ritorno è l'ultimo parametro.
        g.out = params.next();
        g.leaves = leaves && n == p.main;
        // I parametri `own` si liberano a ogni uscita, come le variabili locali.
        for i in (0..f.params).filter(|&i| f.owns[i]) {
            if g.needs_free(f.locals[i]) {
                g.owned.push(i);
            }
        }
        if g.body(&f.body) {
            // Solo le funzioni senza ritorno arrivano in fondo.
            if !g.leaves {
                g.free_from(0, None);
            }
            g.ret(Vec::new());
        }
        g.finish();
        hints.push(std::mem::take(&mut shared.hints));
        bodies.push(ctx.func.clone());
        m.clear_context(&mut ctx);
    }
    let mut extracted = Vec::new();
    let mut done = 0;
    while done < shared.pending.len() {
        let (id, f, par) = shared.pending[done];
        done += 1;
        ctx.func.signature = par_signature(host);
        let mut g = Gen::new(&mut ctx.func, &mut fbc, m, rt, p, &ids, f, &mut shared);
        g.par_body(par);
        g.finish();
        hints.push(std::mem::take(&mut shared.hints));
        extracted.push((id, ctx.func.clone()));
        m.clear_context(&mut ctx);
    }
    Bodies {
        ids,
        bodies,
        extracted,
        hints,
        constants: shared.constants,
    }
}

/// Il CLIF di tutto il programma, per il traduttore verso LLVM.
pub(crate) struct Lowered {
    /// Nome, corpo senza inlining e informazioni a parte.
    pub(crate) functions: Vec<(String, ir::Function, Hints)>,
    /// Funzioni e dati dichiarati e, per un eseguibile, i letterali.
    pub(crate) module: Image,
    /// In `koli run`: il codice ne contiene gli indirizzi.
    _constants: Constants,
}

/// Il CLIF del programma per `koli run --llvm` (`exe` falso: il codice contiene
/// gli indirizzi di questo processo) o per `koli build` (letterali e tabella dei
/// tipi sono simboli).
pub(crate) fn lower(p: &TProgram, opt: bool, exe: bool) -> Lowered {
    let mut m = Image::new(isa(false, exe));
    let constants = if exe {
        Constants::module(&mut m)
    } else {
        Constants::process(descriptors(p))
    };
    let Bodies {
        ids,
        bodies,
        extracted,
        hints,
        constants,
    } = bodies(&mut m, p, opt, false, constants, true);
    let functions = ids
        .into_iter()
        .zip(bodies)
        .chain(extracted)
        .zip(hints)
        .map(|((id, body), h)| {
            let name = m.declarations().get_function_decl(id).linkage_name(id);
            (name.into_owned(), body, h)
        })
        .collect();
    Lowered {
        functions,
        module: m,
        _constants: constants,
    }
}

/// Per ogni parametro di una funzione, se è un puntatore e se è un array intero,
/// e per ogni ritorno il tipo CLIF e se è un puntatore.
pub(crate) type Abi = (Vec<(types::Type, bool, bool)>, Vec<(types::Type, bool)>);

pub(crate) fn abi(p: &TProgram, f: &TFunc) -> Abi {
    let mut params = Vec::new();
    for &t in &f.locals[..f.params] {
        let array = matches!(t, Type::Array(_));
        for (ty, is) in parts(&p.structs, t)
            .into_iter()
            .zip(pointers(&p.structs, t))
        {
            params.push((ty, is, is && array));
        }
    }
    let mut returns: Vec<_> = results(&p.structs, f)
        .into_iter()
        .zip(result_pointers(&p.structs, f))
        .collect();
    // Oltre `MAX_RETURNS` si ritorna da un puntatore, ultimo parametro.
    if returns.len() > MAX_RETURNS {
        params.push((PTR, true, true));
        returns.clear();
    }
    (params, returns)
}

/// Vero se in `stmts` si chiama la funzione `i`.
pub(crate) fn calls(stmts: &[TStmt], i: usize) -> bool {
    fn inside(e: &TExpr, i: usize) -> bool {
        let mut yes = matches!(e.kind, TKind::Call(g, _) if g == i);
        e.each_child(&mut |c| yes |= inside(c, i));
        yes
    }
    stmts.iter().any(|s| {
        let mut yes = false;
        s.each_expr(&mut |e| yes |= inside(e, i));
        s.each_block(&mut |b| yes |= calls(b, i));
        yes
    })
}

/// Quante chiamate a sé stessa fa una funzione di soli scalari e senza cicli:
/// zero per le altre, dove il costo della chiamata non si vede. LLVM da solo non
/// integra una funzione in sé stessa (Cranelift sì, con `Inliner`).
pub(crate) fn self_calls(f: &TFunc, i: usize) -> usize {
    fn count(e: &TExpr, i: usize, calls: &mut usize) {
        *calls += usize::from(matches!(e.kind, TKind::Call(g, _) if g == i));
        e.each_child(&mut |c| count(c, i, calls));
    }
    fn block(stmts: &[TStmt], i: usize, calls: &mut usize, loops: &mut bool) {
        for s in stmts {
            *loops |= matches!(
                s,
                TStmt::While(..) | TStmt::For { .. } | TStmt::ParFor(_) | TStmt::ForEach(_)
            );
            s.each_expr(&mut |e| count(e, i, calls));
            s.each_block(&mut |b| block(b, i, calls, loops));
        }
    }
    let scalars = f.locals[..f.params]
        .iter()
        .all(|t| matches!(t, Type::Scalar(_)));
    let (mut calls, mut loops) = (0, false);
    block(&f.body, i, &mut calls, &mut loops);
    if scalars && !loops {
        calls
    } else {
        0
    }
}

/// I descrittori dei tipi di elemento come li vuole `pe` nell'eseguibile.
pub(crate) fn encoded_types(p: &TProgram) -> Vec<u8> {
    heap::encode(&descriptors(p))
}

/// Corpo di un `par for`: `(lo, hi, env)`, giri contati da zero.
fn par_signature(host: CallConv) -> Signature {
    let mut s = Signature::new(host);
    s.params.extend((0..3).map(|_| AbiParam::new(PTR)));
    s
}

type Pending<'a> = (FuncId, &'a TFunc, &'a TParFor);

/// Variabili catturate da un `par for`, nell'ordine in cui stanno in `env`
/// dopo puntatore dell'array diviso, `by` e inizio.
const ENV_HEADER: i32 = 3;

struct Loop {
    /// Dove salta `continue`.
    next: Block,
    exit: Block,
    /// Valori posseduti prima del corpo: `break` e `continue` liberano quelli dopo.
    owned: usize,
}

struct Gen<'a, 'f> {
    b: FunctionBuilder<'f>,
    m: &'f mut dyn Module,
    rt: Runtime,
    ids: &'f [FuncId],
    p: &'a TProgram,
    f: &'a TFunc,
    /// Dove scrivere il valore di ritorno, se passa da un puntatore.
    out: Option<Value>,
    count_simd: bool,
    shared: &'f mut Shared<'a>,
    entry: Block,
    vars: Vec<Vec<Variable>>,
    /// Variabili con qualcosa da liberare degli scope aperti, in ordine.
    owned: Vec<usize>,
    /// Temporanei dell'istruzione in corso, da liberare alla sua fine.
    temps: Vec<(Vec<Value>, Type)>,
    /// Valori posseduti di una struttura che si sta ancora costruendo: un `try`
    /// che esce a metà li libera.
    held: Vec<(Vec<Value>, Type)>,
    loops: Vec<Loop>,
    /// `main` di un eseguibile: quando ritorna, il programma finisce.
    leaves: bool,
    /// Intervalli noti dei parametri nel punto che si sta generando.
    facts: range::Facts,
    /// Indici con il limite già provato e conti che non possono andare in
    /// overflow, nella copia veloce di un ciclo.
    proven: HashSet<*const TExpr>,
    exact: HashSet<*const TExpr>,
    /// Operazioni che gli intervalli liberano dal controllo e chiamate che
    /// vanno alla gemella, nella copia veloce e nel corpo di una gemella.
    free: HashMap<(*const TExpr, usize), bounds::Free>,
    twin_calls: HashSet<*const TExpr>,
    /// Somme di un indice calcolate senza controllo: per il loro risultato, ciò che
    /// il limite deve ancora escludere.
    pending: HashMap<Value, Vec<line::Pending>>,
    /// Conti e controlli già fatti nel tratto senza diramazioni.
    line: line::Line,
    /// `(array, indice)`: l'indice di un ciclo aperto che sta sempre nell'array.
    inside: Vec<(usize, usize)>,
    /// Le variabili le cui somme di passi piccoli non possono andare in overflow.
    counters: Vec<bool>,
    /// Di ogni variabile, chi possiede la memoria che raggiunge.
    origin: Vec<Option<usize>>,
    /// Le radici dei cicli aperti con il loro scope, e il loro insieme.
    active: Vec<(usize, u32)>,
    set: Option<u32>,
    /// Dove il runtime scrive le `str` che rende: si leggono subito, ne basta uno.
    text_out: Option<ir::StackSlot>,
    /// Le variabili di `fields` che non scappano e, dette, il loro spazio.
    stacked: HashSet<usize>,
    spaces: HashMap<usize, ir::StackSlot>,
    /// Le `str` che i cicli aperti leggono e non cambiano.
    views: HashMap<usize, view::View>,
}

const NO_ARGS: &[BlockArg] = &[];

impl<'a, 'f> Gen<'a, 'f> {
    #[allow(clippy::too_many_arguments)]
    fn new(
        func: &'f mut ir::Function,
        fbc: &'f mut FunctionBuilderContext,
        m: &'f mut dyn Module,
        rt: Runtime,
        p: &'a TProgram,
        ids: &'f [FuncId],
        f: &'a TFunc,
        shared: &'f mut Shared<'a>,
    ) -> Self {
        let mut b = FunctionBuilder::new(func, fbc);
        let entry = b.create_block();
        b.append_block_params_for_function_params(entry);
        b.switch_to_block(entry);
        let vars = f
            .locals
            .iter()
            .map(|&t| {
                parts(&p.structs, t)
                    .into_iter()
                    .map(|t| b.declare_var(t))
                    .collect()
            })
            .collect();
        let stacked = if shared.opt {
            stacked::fields_on_stack(f)
        } else {
            HashSet::new()
        };
        // Un contatore con LLVM può traboccare davvero: un ciclo lo calcola in un colpo.
        let shared_llvm = shared.llvm;
        let counters = if shared.opt && !shared.llvm {
            range::counters(f)
        } else {
            Vec::new()
        };
        Gen {
            b,
            m,
            rt,
            ids,
            p,
            f,
            out: None,
            count_simd: shared.count_simd,
            shared,
            entry,
            vars,
            owned: Vec::new(),
            temps: Vec::new(),
            held: Vec::new(),
            loops: Vec::new(),
            leaves: false,
            facts: range::Facts::default(),
            line: line::Line::default(),
            proven: HashSet::new(),
            exact: HashSet::new(),
            free: HashMap::new(),
            twin_calls: HashSet::new(),
            pending: HashMap::new(),
            inside: Vec::new(),
            counters,
            origin: if shared_llvm {
                alias::origins(f)
            } else {
                Vec::new()
            },
            active: Vec::new(),
            set: None,
            text_out: None,
            stacked,
            spaces: HashMap::new(),
            views: HashMap::new(),
        }
    }

    fn finish(mut self) {
        self.b.seal_all_blocks();
        let config = self.m.target_config();
        self.b.finalize(config);
    }

    fn load_slot(&mut self, ty: types::Type, env: Value, slot: i32) -> Value {
        self.b
            .ins()
            .load(ty, MemFlagsData::trusted(), env, slot * 8)
    }

    /// Il corpo estratto: un ciclo sui giri `lo..hi`, con le variabili catturate da `env`.
    fn par_body(&mut self, par: &'a TParFor) {
        let p = self.b.block_params(self.entry).to_vec();
        let (lo, hi, env) = (p[0], p[1], p[2]);
        let base = self.load_slot(PTR, env, 0);
        self.shared.hints.ptr.insert(base);
        let by = self.load_slot(types::I64, env, 1);
        let start = self.load_slot(types::I64, env, 2);
        let mut slot = ENV_HEADER;
        for &var in &par.captures {
            let values: Vec<Value> = parts(&self.p.structs, self.f.locals[var])
                .into_iter()
                .map(|ty| {
                    slot += 1;
                    self.load_slot(ty, env, slot - 1)
                })
                .collect();
            self.mark_pointers(self.f.locals[var], &values);
            self.def_var(var, &values);
        }
        let size = self.size_of(self.f.locals[par.array]);
        let scopes = self.enter_scopes(&par.body);
        let views = self.open_views(&par.body);
        let k = self.b.declare_var(types::I64);
        self.b.def_var(k, lo);
        let header = self.b.create_block();
        let inside = self.b.create_block();
        let step = self.b.create_block();
        let exit = self.b.create_block();
        self.jump(header);
        self.b.switch_to_block(header);
        let cur = self.b.use_var(k);
        let c = self.b.ins().icmp(IntCC::SignedLessThan, cur, hi);
        self.branch(c, inside, exit);
        self.b.switch_to_block(inside);
        // `inizio + k < fine` e `k * by < len`: nessun overflow.
        let cur = self.b.use_var(k);
        let i = self.b.ins().iadd(start, cur);
        self.shared.hints.nsw.insert(i);
        self.def_var(par.var, &[i]);
        let offset = self.b.ins().imul(cur, by);
        self.shared.hints.nsw.insert(offset);
        let offset = self.b.ins().imul_imm_s(offset, size);
        self.shared.hints.nsw.insert(offset);
        let row = self.b.ins().iadd(base, offset);
        self.def_var(par.row, &[row, by]);
        // `break` non compare nel corpo: l'uscita serve solo a `continue`.
        if self.loop_body(&par.body, step, exit) {
            self.jump(step);
        }
        self.b.switch_to_block(step);
        let cur = self.b.use_var(k);
        let next = self.b.ins().iadd_imm_s(cur, 1);
        self.shared.hints.nsw.insert(next);
        self.b.def_var(k, next);
        self.jump(header);
        self.b.switch_to_block(exit);
        self.close_views(views);
        self.leave_scopes(scopes);
        self.b.ins().return_(&[]);
    }

    /// Valuta estremi e `by`, controlla la divisione, riempie `env` e avvia il runtime.
    fn par_for(&mut self, par: &'a TParFor) {
        let start = self.header(&par.start);
        let end = self.header(&par.end);
        let by = self.header(&par.by);
        let array = self.use_var(par.array);
        let pos = self.int(i64::from(par.span.start));
        let count = self.call(self.rt.split, &[start, end, by, array[1], pos])[0];

        let mut values = vec![array[0], by, start];
        for &var in &par.captures {
            values.extend(self.use_var(var));
        }
        let env = self.spill(&values);

        let n = self.shared.pending.len();
        let host = self.m.target_config().default_call_conv;
        let body = self
            .m
            .declare_function(&format!("p{n}"), Linkage::Local, &par_signature(host))
            .expect("corpo di `par for`");
        self.shared.pending.push((body, self.f, par));
        let body = self.func(body);
        let body = self.b.ins().func_addr(PTR, body);
        self.call(self.rt.par, &[body, count, env]);
    }

    /// Scrive i valori, 8 byte ciascuno, in uno slot nello stack e ne dà l'indirizzo.
    fn spill(&mut self, values: &[Value]) -> Value {
        let slot = self.slot(values.len());
        self.store_parts(values, slot);
        slot
    }

    /// Il tipo degli elementi di un array.
    fn elem_of(&self, array: Type) -> Type {
        match array {
            Type::Array(id) => self.p.types.elem(id),
            _ => unreachable!("serve un array"),
        }
    }

    fn size_of(&self, array: Type) -> i64 {
        elem_size(&self.p.structs, self.elem_of(array))
    }

    /// Legge i valori di un tipo dagli slot di 8 byte che iniziano in `addr`.
    fn load_parts(&mut self, ty: Type, addr: Value) -> Vec<Value> {
        let values: Vec<Value> = parts(&self.p.structs, ty)
            .into_iter()
            .enumerate()
            .map(|(i, t)| {
                self.b
                    .ins()
                    .load(t, MemFlagsData::trusted(), addr, i as i32 * 8)
            })
            .collect();
        self.mark_pointers(ty, &values);
        values
    }

    /// Ricorda quali dei valori di un tipo, appena letti, sono puntatori.
    fn mark_pointers(&mut self, ty: Type, values: &[Value]) {
        for (&v, is) in values.iter().zip(pointers(&self.p.structs, ty)) {
            if is {
                self.shared.hints.ptr.insert(v);
            }
        }
    }

    fn store_parts(&mut self, values: &[Value], addr: Value) {
        for (i, &v) in values.iter().enumerate() {
            let wide = if self.b.func.dfg.value_type(v) == types::I8 {
                self.b.ins().uextend(types::I64, v)
            } else {
                v
            };
            self.b
                .ins()
                .store(MemFlagsData::trusted(), wide, addr, i as i32 * 8);
        }
    }

    fn slot(&mut self, values: usize) -> Value {
        let slot = self.b.create_sized_stack_slot(StackSlotData::new(
            StackSlotKind::ExplicitSlot,
            values as u32 * 8,
            3,
        ));
        self.b.ins().stack_addr(PTR, slot, 0)
    }

    fn func(&mut self, id: FuncId) -> FuncRef {
        self.m.declare_func_in_func(id, self.b.func)
    }

    fn call(&mut self, id: FuncId, args: &[Value]) -> Vec<Value> {
        let f = self.func(id);
        let c = self.b.ins().call(f, args);
        self.b.inst_results(c).to_vec()
    }

    /// Una chiamata del runtime che rende una `str`.
    fn call_text(&mut self, id: FuncId, args: &[Value]) -> Vec<Value> {
        let slot = *self.text_out.get_or_insert_with(|| {
            self.b
                .create_sized_stack_slot(StackSlotData::new(StackSlotKind::ExplicitSlot, 16, 3))
        });
        let out = self.b.ins().stack_addr(PTR, slot, 0);
        self.call(id, &[args, &[out]].concat());
        self.load_parts(Type::Str, out)
    }

    /// Una `str` in prestito.
    fn text(&mut self, e: &TExpr) -> Text {
        let v = self.borrow(e);
        [v[0], v[1]]
    }

    fn int(&mut self, v: i64) -> Value {
        self.b.ins().iconst(types::I64, v)
    }

    fn jump(&mut self, to: Block) {
        self.b.ins().jump(to, NO_ARGS);
    }

    fn branch(&mut self, cond: Value, yes: Block, no: Block) {
        self.b.ins().brif(cond, yes, NO_ARGS, no, NO_ARGS);
    }

    fn trap_if(&mut self, cond: Value, code: i64, pos: u32) {
        let straight = self.line.tail == self.b.current_block();
        let bad = self.b.create_block();
        let ok = self.b.create_block();
        self.b.set_cold_block(bad);
        self.branch(cond, bad, ok);
        self.b.switch_to_block(bad);
        let args = [self.int(code), self.int(i64::from(pos))];
        self.call(self.rt.trap, &args);
        self.b.ins().trap(TrapCode::user(1).expect("codice"));
        self.b.switch_to_block(ok);
        // Un solo predecessore: sigillato subito, le variabili restano gli stessi
        // valori e il riuso dei conti li riconosce.
        self.b.seal_block(ok);
        if straight {
            self.line.tail = Some(ok);
        }
    }

    fn use_var(&mut self, var: usize) -> Vec<Value> {
        self.vars[var].iter().map(|&v| self.b.use_var(v)).collect()
    }

    fn def_var(&mut self, var: usize, values: &[Value]) {
        for (&v, &x) in self.vars[var].iter().zip(values) {
            self.b.def_var(v, x);
        }
    }

    /// Ritorna `false` se il controllo non arriva in fondo: il blocco Cranelift è chiuso.
    fn block(&mut self, stmts: &'a [TStmt]) -> bool {
        self.scope(stmts, true)
    }

    /// Il corpo di una funzione: quello di `main` può lasciare tutto al sistema.
    fn body(&mut self, stmts: &'a [TStmt]) -> bool {
        self.scope(stmts, !self.leaves)
    }

    fn scope(&mut self, stmts: &'a [TStmt], frees: bool) -> bool {
        let mark = self.owned.len();
        let known = self.facts.mark();
        let mut falls = true;
        for s in stmts {
            if !self.stmt(s) {
                falls = false;
                break;
            }
        }
        if falls && frees {
            self.free_from(mark, None);
        }
        self.owned.truncate(mark);
        self.facts.undo(known);
        falls
    }

    /// Il valore di un'intestazione: i suoi temporanei si liberano subito.
    fn header(&mut self, e: &TExpr) -> Value {
        let mark = self.temps.len();
        let v = self.scalar(e);
        self.release_temps(mark);
        v
    }

    fn stmt(&mut self, s: &'a TStmt) -> bool {
        let mark = self.temps.len();
        match s {
            TStmt::Let(var, value) => {
                let v = match &value.kind {
                    TKind::Builtin(Builtin::Fields, args) if self.stacked.contains(var) => {
                        self.fields_into(*var, args, value.pos)
                    }
                    _ => self.take(value),
                };
                self.def_var(*var, &v);
                if self.needs_free(self.f.locals[*var]) {
                    self.owned.push(*var);
                }
            }
            // Un prestito: copia le parole del posto, senza possederle.
            TStmt::Borrow(var, place) => {
                let v = self.borrow(place);
                self.def_var(*var, &v);
            }
            TStmt::Assign { var, value, .. } => {
                if !self.append(*var, value) {
                    // Prima il valore nuovo, poi si libera il vecchio.
                    let v = self.take(value);
                    if self.needs_free(self.f.locals[*var]) {
                        self.free(*var);
                    }
                    self.def_var(*var, &v);
                }
            }
            TStmt::Store {
                place,
                value,
                hoisted,
            } => self.store(place, value, hoisted),
            // Il valore che un `pop` scarta si rilascia con i temporanei.
            TStmt::Call(e) => {
                self.borrow(e);
                // Non ritorna: il blocco finisce qui.
                if matches!(
                    e.kind,
                    TKind::Builtin(Builtin::Panic | Builtin::Uncaught, _)
                ) {
                    self.b.ins().trap(TrapCode::user(1).expect("codice"));
                    self.temps.truncate(mark);
                    return false;
                }
            }
            TStmt::If(arms, els) => {
                if self.shared.opt && self.select_if(arms, els.as_deref()) {
                    return true;
                }
                return self.if_stmt(arms, els.as_deref());
            }
            // Ciclo ruotato: la condizione una volta prima e poi in fondo. Con
            // LLVM no se il corpo ricalcola un suo conto (`zr * zr` in
            // `mandel_par`): scritta due volte, i doppioni non si riuniscono più;
            // ruota da sé. Negli altri casi la forma ruotata gli fa togliere più
            // controlli (misurato su `fannkuch`).
            TStmt::While(cond, body)
                if self.shared.opt && !(self.shared.llvm && recomputed(cond, body)) =>
            {
                let scopes = self.enter_scopes(std::slice::from_ref(s));
                let views = self.open_views(std::slice::from_ref(s));
                let inside = self.b.create_block();
                let next = self.b.create_block();
                let exit = self.b.create_block();
                let c = self.header(cond);
                if let Some((counting, plan)) = self.while_plan(cond, body) {
                    // La copia veloce, come per un `for`.
                    self.shared.copies += 1;
                    let test = self.b.create_block();
                    self.branch(c, test, exit);
                    self.b.switch_to_block(test);
                    self.while_check(&counting, &plan, inside);
                    self.prove(&plan);
                    let quick = self.b.create_block();
                    let again = self.b.create_block();
                    self.jump(quick);
                    self.b.switch_to_block(quick);
                    if self.loop_body(body, again, exit) {
                        self.jump(again);
                    }
                    self.b.switch_to_block(again);
                    let c = self.header(cond);
                    self.branch(c, quick, exit);
                    self.unprove();
                } else {
                    self.branch(c, inside, exit);
                }
                self.b.switch_to_block(inside);
                if self.loop_body(body, next, exit) {
                    self.jump(next);
                }
                self.b.switch_to_block(next);
                let c = self.header(cond);
                self.branch(c, inside, exit);
                self.b.switch_to_block(exit);
                self.close_views(views);
                self.leave_scopes(scopes);
            }
            TStmt::While(cond, body) => {
                let scopes = self.enter_scopes(std::slice::from_ref(s));
                let header = self.b.create_block();
                let inside = self.b.create_block();
                let exit = self.b.create_block();
                self.jump(header);
                self.b.switch_to_block(header);
                let c = self.header(cond);
                self.branch(c, inside, exit);
                self.b.switch_to_block(inside);
                if self.loop_body(body, header, exit) {
                    self.jump(header);
                }
                self.b.switch_to_block(exit);
                self.leave_scopes(scopes);
            }
            TStmt::For {
                var,
                start,
                end,
                body,
            } => {
                let certain = if self.shared.opt {
                    range::whole(&self.p.funcs, *var, start, end, body)
                } else {
                    None
                };
                let mut a = self.header(start);
                let end = self.header(end);
                // Vero se il grosso dei giri lo fa già un ciclo vettoriale o il runtime.
                let mut handled = false;
                if self.shared.opt {
                    // Il ciclo vettoriale, o il conteggio, fa una parte dei giri o nessuno.
                    // Di cicli vettoriali LLVM ne scrive di suoi.
                    if !self.shared.llvm {
                        if let Some(resume) = self.vector_for(*var, a, end, body) {
                            (a, handled) = (resume, true);
                        }
                    }
                    if let Some(resume) = self.count_for(*var, a, end, body) {
                        (a, handled) = (resume, true);
                    }
                }
                let i = self.vars[*var][0];
                self.b.def_var(i, a);
                if self.shared.opt {
                    let exit = self.b.create_block();
                    let scopes = self.enter_scopes(std::slice::from_ref(s));
                    let views = self.open_views(std::slice::from_ref(s));
                    // La coda di un ciclo vettoriale fa al massimo tre giri.
                    let plan = self.group_plan(*var, certain, body).filter(|_| !handled);
                    let slow = self.b.create_block();
                    if let Some(plan) = &plan {
                        self.shared.copies += 1;
                        self.group_check(plan, *var, a, end, slow);
                        self.prove(plan);
                    }
                    // La versione veloce per numeri piccoli sta davanti alle altre.
                    let fast = self
                        .fast_plan(*var, body)
                        .filter(|f| !handled && self.can_hold(f, a, end));
                    let has_fast = fast.is_some();
                    if let Some(fast) = fast {
                        self.shared.fast_copies += 1;
                        // Dove si va se i numeri non sono piccoli.
                        let other = if plan.is_some() {
                            self.b.create_block()
                        } else {
                            slow
                        };
                        self.check_limits(&fast, a, end, other);
                        self.free = fast.free;
                        self.twin_calls = fast.calls;
                        self.rotated(i, a, end, body, certain, exit);
                        self.free.clear();
                        self.twin_calls.clear();
                        if plan.is_some() {
                            self.b.switch_to_block(other);
                            self.b.def_var(i, a);
                        }
                    }
                    if plan.is_some() {
                        self.rotated(i, a, end, body, certain, exit);
                        self.unprove();
                    }
                    if plan.is_some() || has_fast {
                        self.b.switch_to_block(slow);
                        self.b.def_var(i, a);
                    }
                    self.rotated(i, a, end, body, certain, exit);
                    self.b.switch_to_block(exit);
                    self.close_views(views);
                    self.leave_scopes(scopes);
                    return true;
                }
                let header = self.b.create_block();
                let inside = self.b.create_block();
                let step = self.b.create_block();
                let exit = self.b.create_block();
                self.jump(header);
                self.b.switch_to_block(header);
                let cur = self.b.use_var(i);
                let c = self.b.ins().icmp(IntCC::SignedLessThan, cur, end);
                self.branch(c, inside, exit);
                self.b.switch_to_block(inside);
                if self.loop_body(body, step, exit) {
                    self.jump(step);
                }
                self.b.switch_to_block(step);
                // Non va in overflow: qui vale `i < end`.
                let cur = self.b.use_var(i);
                let one = self.int(1);
                let next = self.b.ins().iadd(cur, one);
                self.shared.hints.nsw.insert(next);
                self.b.def_var(i, next);
                self.jump(header);
                self.b.switch_to_block(exit);
            }
            TStmt::ParFor(par) => self.par_for(par),
            TStmt::ForEach(each) => {
                let scopes = self.enter_scopes(std::slice::from_ref(s));
                let views = self.open_views(std::slice::from_ref(s));
                self.for_each(each);
                self.close_views(views);
                self.leave_scopes(scopes);
            }
            TStmt::Match(m) => return self.match_stmt(m),
            TStmt::Break | TStmt::Continue => {
                let l = self.loops.last().expect("ciclo");
                let (target, mark) = match s {
                    TStmt::Break => (l.exit, l.owned),
                    _ => (l.next, l.owned),
                };
                self.free_from(mark, None);
                self.jump(target);
                return false;
            }
            TStmt::Return(value) => {
                // Il valore si calcola prima di liberare: può leggere gli array.
                // Una variabile locale si cede senza toccare il conteggio.
                let mut moved = None;
                let v = match value {
                    Some(e) => match e.kind {
                        TKind::Var(var) if self.owned.contains(&var) => {
                            moved = Some(var);
                            self.use_var(var)
                        }
                        _ => self.take(e),
                    },
                    None => Vec::new(),
                };
                self.release_temps(mark);
                if !self.leaves {
                    self.free_from(0, moved);
                }
                self.ret(v);
                return false;
            }
        }
        self.release_temps(mark);
        true
    }

    /// Il ritorno: i valori di `ret` e, dopo, quelli che la funzione può aver
    /// cambiato nei parametri `mut`, che tornano del chiamante.
    fn ret(&mut self, mut values: Vec<Value>) {
        for (param, at, _) in returned(&self.p.structs, self.f) {
            values.push(self.b.use_var(self.vars[param][at]));
        }
        match self.out {
            Some(out) => {
                self.store_parts(&values, out);
                self.b.ins().return_(&[]);
            }
            None => {
                self.b.ins().return_(&values);
            }
        }
    }

    /// Un'assegnazione a un posto: indici, valore, percorso e controlli,
    /// scrittura, rilascio del vecchio.
    fn store(&mut self, place: &Place, value: &TExpr, hoisted: &[(usize, TExpr)]) {
        for (var, index) in hoisted {
            let i = self.scalar(index);
            self.def_var(*var, &[i]);
        }
        if let Some((read, rest)) = appended(place, value) {
            return self.append_at(place, read, rest);
        }
        let (root, indices) = self.indices(place);
        let v = self.take(value);
        let loc = self.locate(place, root, &indices);
        let ty = value.ty.expect("tipo");
        if self.needs_free(ty) {
            let old = self.read(&loc, ty);
            self.write(&loc, ty, &v);
            self.release(&old, ty);
        } else {
            self.write(&loc, ty, &v);
        }
    }

    /// Come `append`, per un campo o un elemento. Gli operandi non possono
    /// cambiare la radice, quindi il posto si percorre prima di calcolarli, come
    /// quando il primo di loro è la lettura del posto stesso.
    fn append_at(&mut self, place: &Place, read: &Place, rest: &[(BinOp, u32, TExpr)]) {
        let (root, indices) = self.indices(place);
        // Il primo controllo che può fallire è quello della lettura a destra.
        let loc = self.locate(read, root, &indices);
        let words: Vec<Text> = rest.iter().map(|r| self.text(&r.2)).collect();
        let current = self.read(&loc, Type::Str);
        let new = self.extended([current[0], current[1]], &words, rest[0].1);
        // La stringa di prima l'ha consumata `append`: non va rilasciata.
        self.write(&loc, Type::Str, &new);
    }

    /// `s = s + a + b` accoda a `s`, sul posto se non è condivisa.
    fn append(&mut self, var: usize, value: &TExpr) -> bool {
        let TKind::Chain(first, rest) = &value.kind else {
            return false;
        };
        let own = matches!(first.kind, TKind::Var(v) if v == var);
        if !own || value.ty != Some(Type::Str) || rest.iter().any(|r| r.0 != BinOp::Add) {
            return false;
        }
        if self.shared.opt && self.append_slice(var, rest) {
            return true;
        }
        // Prima tutti gli operandi: il conteggio di `s` si guarda dopo.
        let words: Vec<Text> = rest.iter().map(|r| self.text(&r.2)).collect();
        let current = self.use_var(var);
        let new = self.extended([current[0], current[1]], &words, rest[0].1);
        self.def_var(var, &new);
        true
    }

    /// `s = s + slice(t, a, b)` in una sola chiamata, con gli stessi trap
    /// nello stesso ordine. `t` può essere `s`.
    fn append_slice(&mut self, var: usize, rest: &[(BinOp, u32, TExpr)]) -> bool {
        let [(_, plus, slice)] = rest else {
            return false;
        };
        let TKind::Builtin(Builtin::Slice, args) = &slice.kind else {
            return false;
        };
        let single = grow::one_byte(&args[1], &args[2]);
        let source = self.text(&args[0]);
        let a = self.scalar(&args[1]);
        let b = self.scalar(&args[2]);
        let current = self.use_var(var);
        // Due posizioni: dell'indice della fetta e della memoria dell'accodamento.
        let pos = self.int((u64::from(*plus) << 32 | u64::from(slice.pos)) as i64);
        let args = [current[0], current[1], source[0], source[1], a, b, pos];
        let new = if single {
            self.with_byte(source, a, slice.pos, &args)
        } else {
            self.call_text(self.rt.append_slice, &args)
        };
        self.def_var(var, &new);
        true
    }

    /// Il ciclo di un `for` con la condizione in fondo, a partire da `i = a`.
    /// Chiude il blocco corrente; si esce in `exit`.
    fn rotated(
        &mut self,
        i: Variable,
        a: Value,
        end: Value,
        body: &'a [TStmt],
        certain: Option<(usize, usize)>,
        exit: Block,
    ) {
        let inside = self.b.create_block();
        let step = self.b.create_block();
        let c = self.b.ins().icmp(IntCC::SignedLessThan, a, end);
        self.branch(c, inside, exit);
        self.b.switch_to_block(inside);
        self.inside.extend(certain);
        if self.loop_body(body, step, exit) {
            self.jump(step);
        }
        if certain.is_some() {
            self.inside.pop();
        }
        self.b.switch_to_block(step);
        // Non va in overflow: qui vale `i < end`.
        let cur = self.b.use_var(i);
        let next = self.b.ins().iadd_imm_s(cur, 1);
        self.shared.hints.nsw.insert(next);
        self.b.def_var(i, next);
        let c = self.b.ins().icmp(IntCC::SignedLessThan, next, end);
        self.branch(c, inside, exit);
    }

    fn loop_body(&mut self, body: &'a [TStmt], next: Block, exit: Block) -> bool {
        self.loops.push(Loop {
            next,
            exit,
            owned: self.owned.len(),
        });
        let falls = self.block(body);
        self.loops.pop();
        falls
    }

    fn if_stmt(&mut self, arms: &'a [(TExpr, TBlock)], els: Option<&'a [TStmt]>) -> bool {
        // Il blocco di unione esiste solo se qualche ramo ci arriva.
        let mut merge = None;
        let known = self.facts.mark();
        let mut arm_falls = false;
        for (cond, body) in arms {
            let c = self.header(cond);
            let yes = self.b.create_block();
            let no = self.b.create_block();
            self.branch(c, yes, no);
            self.b.switch_to_block(yes);
            let before = self.facts.mark();
            self.learn(cond, true);
            let falls = self.block(body);
            self.facts.undo(before);
            if falls {
                arm_falls = true;
                let m = *merge.get_or_insert_with(|| self.b.create_block());
                self.jump(m);
            }
            self.b.switch_to_block(no);
            self.learn(cond, false);
        }
        if els.is_none_or(|e| self.block(e)) {
            let m = *merge.get_or_insert_with(|| self.b.create_block());
            self.jump(m);
        }
        // Se nessun ramo arriva in fondo e non c'è `else`, dopo l'`if` le
        // condizioni sono tutte false: lo si ricorda fino alla fine del blocco.
        if arm_falls || els.is_some() {
            self.facts.undo(known);
        }
        match merge {
            Some(m) => {
                self.b.switch_to_block(m);
                true
            }
            None => false,
        }
    }

    fn scalar(&mut self, e: &TExpr) -> Value {
        let v = self.expr(e);
        assert_eq!(v.len(), 1);
        v[0]
    }

    /// I valori di un'espressione, come li elenca `parts`; nessuno per una chiamata
    /// senza ritorno.
    fn expr(&mut self, e: &TExpr) -> Vec<Value> {
        let v = match &e.kind {
            TKind::Int(v) => self.int(*v),
            TKind::Float(v) => self.b.ins().f64const(*v),
            TKind::Bool(v) => self.b.ins().iconst(types::I8, i64::from(*v)),
            TKind::Var(var) => return self.use_var(*var),
            TKind::Move(var) => return self.cede(*var),
            TKind::Str(bytes) => {
                let words = self.shared.constants.literal(self.m, &mut self.b, bytes);
                return words.to_vec();
            }
            TKind::Place(p) => {
                let (root, indices) = self.indices(p);
                let loc = self.locate(p, root, &indices);
                return self.read(&loc, e.ty.expect("tipo"));
            }
            TKind::Mut(_) => unreachable!("un posto `mut` si usa solo come argomento"),
            TKind::Build(fields) => {
                let mark = self.held.len();
                let values = fields.iter().flat_map(|f| self.take_held(f)).collect();
                self.held.truncate(mark);
                return values;
            }
            TKind::Call(f, args) => return self.user_call(e, *f, args),
            TKind::Builtin(b, args) => return self.builtin(*b, args, e),
            TKind::Array(items) => return self.array_literal(items, e),
            TKind::Extern(k) => return self.external(*k, e),
            TKind::Else(value, other) => return self.or_else(value, other),
            TKind::Try(x) => return self.try_value(x, e.ty),
            TKind::IsNone(x) => {
                let tag = self.borrow(x)[0];
                self.b.ins().icmp_imm_s(IntCC::Equal, tag, 0)
            }
            TKind::Variant(case, args) => {
                return self.variant(*case, args, e.ty.expect("tipo"));
            }
            TKind::Payload { var, slots, take } => {
                return self.payload(*var, slots, *take, e.ty.expect("tipo"));
            }
            TKind::Neg(x) => {
                let v = self.scalar(x);
                if e.ty == Some(Type::Scalar(Scalar::F64)) {
                    self.b.ins().fneg(v)
                } else {
                    if self.free_at((e, 0)).is_none() {
                        let min = self.b.ins().icmp_imm_s(IntCC::Equal, v, i64::MIN);
                        self.trap_if(min, T_OVERFLOW, e.pos);
                    }
                    self.b.ins().ineg(v)
                }
            }
            TKind::Not(x) => {
                let v = self.scalar(x);
                self.b.ins().bxor_imm_u(v, 1)
            }
            TKind::Chain(first, rest) if first.ty == Some(Type::Str) => {
                return self.str_chain(first, rest);
            }
            // Nella copia veloce di un ciclo: non può andare in overflow.
            TKind::Chain(first, rest) if self.exact.contains(&(e as *const TExpr)) => {
                let mut acc = self.scalar(first);
                for (op, _, rhs) in rest {
                    let r = self.scalar(rhs);
                    acc = match op {
                        BinOp::Add => self.b.ins().iadd(acc, r),
                        BinOp::Sub => self.b.ins().isub(acc, r),
                        _ => self.b.ins().imul(acc, r),
                    };
                    // Provato prima del ciclo: LLVM deve saperlo, o l'indice non
                    // diventa un passo del ciclo.
                    self.shared.hints.nsw.insert(acc);
                }
                acc
            }
            TKind::Chain(..) if self.shared.opt && select::power_test(e).is_some() => {
                let (x, mask, ne) = select::power_test(e).expect("appena visto");
                let x = self.scalar(x);
                let low = self.b.ins().band_imm_s(x, mask);
                let cc = if ne { IntCC::NotEqual } else { IntCC::Equal };
                self.b.ins().icmp_imm_s(cc, low, 0)
            }
            TKind::Chain(..) if self.counter_step(e).is_some() => {
                let (v, k) = self.counter_step(e).expect("appena visto");
                let v = self.use_var(v)[0];
                self.b.ins().iadd_imm_s(v, k)
            }
            TKind::Chain(..) if self.safe_linear(e).is_some() => {
                self.safe_linear(e).expect("appena visto").emit(self)
            }
            TKind::Chain(first, rest) => {
                let mut ty = first.ty;
                let mut acc = self.scalar(first);
                for (i, (op, pos, rhs)) in rest.iter().enumerate() {
                    if matches!(op, BinOp::And | BinOp::Or) {
                        acc = self.short_circuit(*op, acc, rhs);
                        continue;
                    }
                    let r = self.scalar(rhs);
                    let float = ty == Some(Type::Scalar(Scalar::F64));
                    let at = (e as *const TExpr, i);
                    let free = self.free_at(at);
                    acc = if let Some(free) = free {
                        self.free_op(free, *op, acc, r, *pos)
                    } else if float {
                        self.float_op(*op, acc, r)
                    } else {
                        self.int_op(*op, acc, r, *pos)
                    };
                    if matches!(
                        op,
                        BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge
                    ) {
                        ty = Some(Type::Scalar(Scalar::Bool));
                    }
                }
                acc
            }
        };
        vec![v]
    }

    /// I parametri vanno in uno slot, e il runtime scrive la risposta in un altro.
    fn external(&mut self, k: usize, e: &TExpr) -> Vec<Value> {
        let x = &self.p.externs[k];
        // Le matematiche vanno dirette, con i valori nei registri.
        if let Some(op) = native::math_op(&x.name).filter(|_| x.library == "koli") {
            let first = self.use_var(0)[0];
            let second = if self.f.params > 1 {
                self.use_var(1)[0]
            } else {
                self.b.ins().f64const(0.0)
            };
            let op = self.int(op as i64);
            return self.call(self.rt.math, &[op, first, second]);
        }
        if x.library == "koli" && x.name == "native_hash" {
            let args: Vec<Value> = (0..self.f.params).flat_map(|p| self.use_var(p)).collect();
            return self.call(self.rt.hash, &args);
        }
        let decl = format!("{}\0{}\0{}", x.library, x.name, x.signature);
        let params: Vec<Value> = (0..self.f.params).flat_map(|p| self.use_var(p)).collect();
        let args = self.slot(params.len().max(1));
        self.store_parts(&params, args);
        let places = e.ty.map_or(1, |t| parts(&self.p.structs, t).len());
        let out = self.slot(places.max(1));
        let [word, tail] = self
            .shared
            .constants
            .literal(self.m, &mut self.b, decl.as_bytes());
        let k = self.int(k as i64);
        let pos = self.int(i64::from(e.pos));
        self.call(self.rt.external, &[k, word, tail, args, out, pos]);
        match e.ty {
            Some(t) => self.load_parts(t, out),
            None => Vec::new(),
        }
    }

    /// Gli argomenti sono in prestito. Di un posto `mut` si calcolano gli indici
    /// al suo turno e l'indirizzo dopo tutti gli argomenti; ciò che la funzione
    /// può aver cambiato si riscrive nello stesso posto.
    fn user_call(&mut self, at: &TExpr, f: usize, args: &[TExpr]) -> Vec<Value> {
        let owns = &self.p.funcs[f].owns;
        let mut each = Vec::with_capacity(args.len());
        let mut places = Vec::new();
        let mark = self.held.len();
        for (a, &own) in args.iter().zip(owns) {
            match &a.kind {
                // Ceduto: lo libera la funzione chiamata.
                _ if own => each.push(self.take_held(a)),
                TKind::Mut(p) => {
                    let (root, indices) = self.indices(p);
                    places.push((each.len(), a, p, root, indices));
                    each.push(Vec::new());
                }
                _ => each.push(self.borrow(a)),
            }
        }
        // Da qui la chiamata si fa di sicuro: i valori ceduti sono suoi.
        self.held.truncate(mark);
        let mut locs = Vec::with_capacity(places.len());
        for (slot, a, p, root, indices) in places {
            let ty = a.ty.expect("tipo");
            let loc = self.locate(p, root, &indices);
            each[slot] = self.read(&loc, ty);
            locs.push((slot, loc, ty));
        }
        let mut values: Vec<Value> = each.concat();
        let callee = &self.p.funcs[f];
        let types = results(&self.p.structs, callee);
        let out = (types.len() > MAX_RETURNS).then(|| self.slot(types.len()));
        values.extend(out);
        let id = match self.shared.twins.get(&f) {
            Some(twin) if self.twin_calls.contains(&(at as *const TExpr)) => self.ids[twin.id],
            _ => self.ids[f],
        };
        let mut result = self.call(id, &values);
        if let Some(out) = out {
            result = types
                .iter()
                .enumerate()
                .map(|(i, &t)| {
                    let flags = MemFlagsData::trusted();
                    self.b.ins().load(t, flags, out, i as i32 * 8)
                })
                .collect();
        }
        for (&v, is) in result.iter().zip(result_pointers(&self.p.structs, callee)) {
            if is {
                self.shared.hints.ptr.insert(v);
            }
        }
        let back = returned(&self.p.structs, callee);
        let new = result.split_off(result.len() - back.len());
        for (slot, loc, ty) in locs {
            for (&(param, at, _), &v) in back.iter().zip(&new) {
                if param == slot {
                    self.write_part(&loc, ty, at, v);
                }
            }
        }
        result
    }

    /// Concatenazione, con una sola allocazione, oppure un confronto fra stringhe.
    fn str_chain(&mut self, first: &TExpr, rest: &[(BinOp, u32, TExpr)]) -> Vec<Value> {
        let (op, pos, _) = rest[0];
        if op == BinOp::Add {
            let mut words = self.text(first).to_vec();
            for (_, _, r) in rest {
                words.extend(self.text(r));
            }
            let list = self.spill(&words);
            let n = self.int(rest.len() as i64 + 1);
            let pos = self.int(i64::from(pos));
            return self.call_text(self.rt.concat, &[list, n, pos]);
        }
        let a = self.text(first);
        let b = self.text(&rest[0].2);
        if self.shared.opt && matches!(op, BinOp::Eq | BinOp::Ne) {
            let equal = self.str_equal(a, b);
            return vec![if op == BinOp::Eq {
                equal
            } else {
                self.b.ins().bxor_imm_u(equal, 1)
            }];
        }
        let order = self.call(self.rt.str_cmp, &[a[0], a[1], b[0], b[1]])[0];
        let cc = match op {
            BinOp::Eq => IntCC::Equal,
            BinOp::Ne => IntCC::NotEqual,
            BinOp::Lt => IntCC::SignedLessThan,
            BinOp::Le => IntCC::SignedLessThanOrEqual,
            BinOp::Gt => IntCC::SignedGreaterThan,
            BinOp::Ge => IntCC::SignedGreaterThanOrEqual,
            _ => unreachable!("escluso dal controllo dei tipi"),
        };
        vec![self.b.ins().icmp_imm_s(cc, order, 0)]
    }

    /// Vero se due `str` sono uguali, dati i loro valori: per i rami di `match`.
    fn text_equal(&mut self, a: &[Value], b: &[Value]) -> Value {
        if self.shared.opt {
            return self.str_equal([a[0], a[1]], [b[0], b[1]]);
        }
        let order = self.call(self.rt.str_cmp, &[a[0], a[1], b[0], b[1]])[0];
        self.b.ins().icmp_imm_s(IntCC::Equal, order, 0)
    }

    fn short_circuit(&mut self, op: BinOp, left: Value, rhs: &TExpr) -> Value {
        let more = self.b.create_block();
        let done = self.b.create_block();
        let result = self.b.append_block_param(done, types::I8);
        let keep = [BlockArg::Value(left)];
        if op == BinOp::And {
            self.b.ins().brif(left, more, NO_ARGS, done, &keep);
        } else {
            self.b.ins().brif(left, done, &keep, more, NO_ARGS);
        }
        self.b.switch_to_block(more);
        // I temporanei del lato destro esistono solo su questo percorso.
        let r = self.header(rhs);
        self.b.ins().jump(done, &[BlockArg::Value(r)]);
        self.b.switch_to_block(done);
        result
    }

    fn float_op(&mut self, op: BinOp, a: Value, b: Value) -> Value {
        let cc = match op {
            BinOp::Add => return self.b.ins().fadd(a, b),
            BinOp::Sub => return self.b.ins().fsub(a, b),
            BinOp::Mul => return self.b.ins().fmul(a, b),
            BinOp::Div => return self.b.ins().fdiv(a, b),
            BinOp::Eq => FloatCC::Equal,
            BinOp::Ne => FloatCC::NotEqual,
            BinOp::Lt => FloatCC::LessThan,
            BinOp::Le => FloatCC::LessThanOrEqual,
            BinOp::Gt => FloatCC::GreaterThan,
            BinOp::Ge => FloatCC::GreaterThanOrEqual,
            BinOp::Rem | BinOp::And | BinOp::Or => unreachable!("escluso dal controllo dei tipi"),
        };
        self.b.ins().fcmp(cc, a, b)
    }

    /// Operazioni su `i64` e uguaglianza su `bool`.
    fn int_op(&mut self, op: BinOp, a: Value, b: Value, pos: u32) -> Value {
        let cc = match op {
            BinOp::Add | BinOp::Sub | BinOp::Mul => {
                return if self.shared.opt {
                    self.line_int(op, a, b, pos)
                } else {
                    self.checked_int(op, a, b, pos)
                };
            }
            BinOp::Div | BinOp::Rem => {
                // Un letterale diverso da 0 e da -1 non può andare in trap.
                let known = self.shared.opt && self.const_of(b).is_some_and(|d| d != 0 && d != -1);
                if known {
                    return if op == BinOp::Div {
                        self.b.ins().sdiv(a, b)
                    } else {
                        self.b.ins().srem(a, b)
                    };
                }
                // I controlli precedono l'istruzione, che così non trappa mai da sola.
                let zero = self.b.ins().icmp_imm_s(IntCC::Equal, b, 0);
                self.trap_if(zero, T_DIV_ZERO, pos);
                let min = self.b.ins().icmp_imm_s(IntCC::Equal, a, i64::MIN);
                let neg = self.b.ins().icmp_imm_s(IntCC::Equal, b, -1);
                let both = self.b.ins().band(min, neg);
                self.trap_if(both, T_OVERFLOW, pos);
                return if op == BinOp::Div {
                    self.b.ins().sdiv(a, b)
                } else {
                    self.b.ins().srem(a, b)
                };
            }
            BinOp::Eq => IntCC::Equal,
            BinOp::Ne => IntCC::NotEqual,
            BinOp::Lt => IntCC::SignedLessThan,
            BinOp::Le => IntCC::SignedLessThanOrEqual,
            BinOp::Gt => IntCC::SignedGreaterThan,
            BinOp::Ge => IntCC::SignedGreaterThanOrEqual,
            BinOp::And | BinOp::Or => unreachable!("cortocircuito gestito a parte"),
        };
        self.b.ins().icmp(cc, a, b)
    }

    /// Come fare un'operazione senza controllo, se si può: per la copia in corso o
    /// per tutto il programma.
    fn free_at(&self, at: (*const TExpr, usize)) -> Option<bounds::Free> {
        let known = self.shared.known.ops.get(&at).copied();
        bounds::Free::best(self.free.get(&at).copied(), known)
    }

    /// `+ - *` con il controllo dell'overflow.
    fn checked_int(&mut self, op: BinOp, a: Value, b: Value, pos: u32) -> Value {
        let (r, overflow) = match op {
            BinOp::Add => self.b.ins().sadd_overflow(a, b),
            BinOp::Sub => self.b.ins().ssub_overflow(a, b),
            _ => self.b.ins().smul_overflow(a, b),
        };
        self.trap_if(overflow, T_OVERFLOW, pos);
        r
    }

    /// `parse_i64` e `parse_f64` con una sola lettura del testo: il valore che prende
    /// il posto di uno mancante è uno che quasi nessun testo dà, e solo se torna
    /// quello si chiede se il numero c'è. `i64::MIN` si scrive; il `NaN` scelto no.
    fn parse(&mut self, s: Text, float: bool, ty: Type) -> Vec<Value> {
        const NO_F64: u64 = 0x7ff4_0000_6b6f_6c69;
        let (check, parse, sentinel) = if float {
            (self.rt.is_f64, self.rt.parse_f64, NO_F64 as i64)
        } else {
            (self.rt.is_i64, self.rt.parse_i64, i64::MIN)
        };
        let other = if float {
            self.b.ins().f64const(f64::from_bits(NO_F64))
        } else {
            self.int(sentinel)
        };
        let value = self.call(parse, &[s[0], s[1], other])[0];
        let bits = if float {
            self.b.ins().bitcast(types::I64, MemFlagsData::new(), value)
        } else {
            value
        };
        let doubt = self.b.ins().icmp_imm_s(IntCC::Equal, bits, sentinel);
        let ask = self.b.create_block();
        let done = self.b.create_block();
        let held = if float { types::F64 } else { types::I64 };
        let present = self.b.append_block_param(done, types::I64);
        let result = self.b.append_block_param(done, held);
        let one = self.int(1);
        self.b.ins().brif(
            doubt,
            ask,
            NO_ARGS,
            done,
            &[BlockArg::Value(one), BlockArg::Value(value)],
        );
        self.b.switch_to_block(ask);
        let there = self.call(check, &s)[0];
        // Se il testo non è un numero, il valore resta 0: il posto è vuoto.
        let zero = if float {
            self.b.ins().f64const(0.0)
        } else {
            self.int(0)
        };
        let kept = self.b.ins().select(there, value, zero);
        self.b
            .ins()
            .jump(done, &[BlockArg::Value(there), BlockArg::Value(kept)]);
        self.b.switch_to_block(done);
        self.present(present, result, ty)
    }

    fn builtin(&mut self, b: Builtin, args: &[TExpr], e: &TExpr) -> Vec<Value> {
        let pos = i64::from(e.pos);
        match b {
            Builtin::Print if args.len() > 1 => {
                self.print_many(args);
                Vec::new()
            }
            Builtin::Split => self.split(args, e.pos),
            Builtin::Panic => {
                let [a, b] = self.text(&args[0]);
                let pos = self.int(pos);
                self.call(self.rt.panic, &[a, b, pos]);
                Vec::new()
            }
            Builtin::Uncaught => {
                let text = self.text(&args[0]);
                self.call(self.rt.fail, &text);
                Vec::new()
            }
            Builtin::Fields => self.fields(args, e.pos),
            Builtin::Trim => {
                let [a, b] = self.text(&args[0]);
                let pos = self.int(pos);
                self.call_text(self.rt.trim, &[a, b, pos])
            }
            // La stringa di un byte è le sue due parole: niente chiamata.
            Builtin::Chr if self.shared.opt => {
                let c = self.scalar(&args[0]);
                let bad = self.b.ins().icmp_imm_u(IntCC::UnsignedGreaterThan, c, 255);
                self.trap_if(bad, T_BYTE, e.pos);
                vec![c, self.int(1 << 56)]
            }
            Builtin::Chr => {
                let c = self.scalar(&args[0]);
                let pos = self.int(pos);
                self.call_text(self.rt.chr, &[c, pos])
            }
            Builtin::StartsWith | Builtin::EndsWith => {
                let s = self.text(&args[0]);
                let part = self.text(&args[1]);
                let f = if b == Builtin::StartsWith {
                    self.rt.starts_with
                } else {
                    self.rt.ends_with
                };
                let yes = self.call(f, &[s[0], s[1], part[0], part[1]])[0];
                vec![self.b.ins().ireduce(types::I8, yes)]
            }
            Builtin::Join => self.join(args, e.pos),
            Builtin::AllIn => self.all_in(args),
            Builtin::Sort => {
                self.sort(args);
                Vec::new()
            }
            Builtin::Swap => {
                self.swap(args, e.pos);
                Vec::new()
            }
            Builtin::IndexOf => self.index_of(args, e.ty.expect("tipo")),
            Builtin::Push => {
                self.push(args, e.pos);
                Vec::new()
            }
            Builtin::Pop => self.pop(args, e),
            Builtin::Print if args[0].ty == Some(Type::Str) => {
                let v = self.text(&args[0]);
                self.call(self.rt.print_str, &v);
                Vec::new()
            }
            Builtin::Print => {
                let v = self.scalar(&args[0]);
                match args[0].ty {
                    Some(Type::Scalar(Scalar::F64)) => self.call(self.rt.print_f64, &[v]),
                    Some(Type::Scalar(Scalar::Bool)) => {
                        let wide = self.b.ins().uextend(types::I64, v);
                        self.call(self.rt.print_bool, &[wide])
                    }
                    Some(Type::Scalar(Scalar::I64)) => self.call(self.rt.print_i64, &[v]),
                    _ => unreachable!("`print` vuole uno scalare"),
                };
                Vec::new()
            }
            Builtin::Array => {
                let len = self.scalar(&args[0]);
                self.filled(len, &args[1], e.ty.expect("tipo"), e.pos)
            }
            Builtin::Len if args[0].ty == Some(Type::Str) => {
                let s = self.text(&args[0]);
                vec![self.str_len(s)]
            }
            Builtin::Len => match &args[0].kind {
                // Per sapere quanti sono i pezzi non serve farli.
                TKind::Builtin(Builtin::Split, of) => {
                    let ([a, b], [c, d]) = (self.text(&of[0]), self.text(&of[1]));
                    let pos = self.int(i64::from(args[0].pos));
                    self.call(self.rt.split_count, &[a, b, c, d, pos])
                }
                TKind::Builtin(Builtin::Fields, of) => {
                    let text = self.text(&of[0]);
                    self.call(self.rt.fields_count, &text)
                }
                _ => vec![self.borrow(&args[0])[1]],
            },
            Builtin::Copy => {
                let v = self.borrow(&args[0]);
                self.deep_copy(v, e.ty.expect("tipo"), e.pos)
            }
            Builtin::Slice if self.shared.opt => self.slice(args, e.pos),
            Builtin::Slice => {
                let s = self.text(&args[0]);
                let a = self.scalar(&args[1]);
                let b = self.scalar(&args[2]);
                let pos = self.int(pos);
                self.call_text(self.rt.slice, &[s[0], s[1], a, b, pos])
            }
            Builtin::ToStr => {
                let v = self.scalar(&args[0]);
                let pos = self.int(pos);
                match args[0].ty {
                    Some(Type::Scalar(Scalar::I64)) => {
                        self.call_text(self.rt.str_of_i64, &[v, pos])
                    }
                    Some(Type::Scalar(Scalar::F64)) => {
                        self.call_text(self.rt.str_of_f64, &[v, pos])
                    }
                    Some(Type::Scalar(Scalar::Bool)) => {
                        let wide = self.b.ins().uextend(types::I64, v);
                        self.call_text(self.rt.str_of_bool, &[wide, pos])
                    }
                    _ => unreachable!("`to_str` vuole uno scalare"),
                }
            }
            Builtin::ParseI64 | Builtin::ParseF64 if self.shared.opt => {
                let s = self.text(&args[0]);
                self.parse(s, b == Builtin::ParseF64, e.ty.expect("tipo"))
            }
            Builtin::ParseI64 | Builtin::ParseF64 => {
                let s = self.text(&args[0]);
                let float = b == Builtin::ParseF64;
                let (check, parse) = if float {
                    (self.rt.is_f64, self.rt.parse_f64)
                } else {
                    (self.rt.is_i64, self.rt.parse_i64)
                };
                let present = self.call(check, &s)[0];
                // Se il testo non è un numero, il valore resta 0: il posto è vuoto.
                let other = if float {
                    self.b.ins().f64const(0.0)
                } else {
                    self.int(0)
                };
                let value = self.call(parse, &[s[0], s[1], other])[0];
                self.present(present, value, e.ty.expect("tipo"))
            }
            Builtin::BitNot => {
                let v = self.scalar(&args[0]);
                vec![self.b.ins().bxor_imm_s(v, -1)]
            }
            Builtin::BitAnd
            | Builtin::BitOr
            | Builtin::BitXor
            | Builtin::WrappingAdd
            | Builtin::WrappingMul => {
                let x = self.scalar(&args[0]);
                let y = self.scalar(&args[1]);
                vec![match b {
                    Builtin::BitAnd => self.b.ins().band(x, y),
                    Builtin::BitOr => self.b.ins().bor(x, y),
                    Builtin::BitXor => self.b.ins().bxor(x, y),
                    // Senza `nsw`: il giro è il risultato voluto.
                    Builtin::WrappingAdd => self.b.ins().iadd(x, y),
                    _ => self.b.ins().imul(x, y),
                }]
            }
            Builtin::Shl | Builtin::Shr => {
                let x = self.scalar(&args[0]);
                let n = self.scalar(&args[1]);
                // `ishl` e `ushr` prendono `n` modulo 64: il controllo viene prima.
                // Senza segno, un `n` negativo è enorme.
                if self.free_at((e, 0)).is_none() {
                    let bad = self
                        .b
                        .ins()
                        .icmp_imm_u(IntCC::UnsignedGreaterThanOrEqual, n, 64);
                    self.trap_if(bad, T_SHIFT, e.pos);
                }
                vec![if b == Builtin::Shl {
                    self.b.ins().ishl(x, n)
                } else {
                    self.b.ins().ushr(x, n)
                }]
            }
            Builtin::ReadInput => {
                let pos = self.int(pos);
                self.call_text(self.rt.read_input, &[pos])
            }
            Builtin::Sqrt => {
                let v = self.scalar(&args[0]);
                vec![self.b.ins().sqrt(v)]
            }
            Builtin::Abs => {
                let v = self.scalar(&args[0]);
                if args[0].ty == Some(Type::Scalar(Scalar::F64)) {
                    return vec![self.b.ins().fabs(v)];
                }
                if self.free_at((e, 0)).is_none() {
                    let min = self.b.ins().icmp_imm_s(IntCC::Equal, v, i64::MIN);
                    self.trap_if(min, T_OVERFLOW, e.pos);
                }
                let negative = self.b.ins().icmp_imm_s(IntCC::SignedLessThan, v, 0);
                let opposite = self.b.ins().ineg(v);
                vec![self.b.ins().select(negative, opposite, v)]
            }
            Builtin::Min | Builtin::Max => {
                let x = self.scalar(&args[0]);
                let y = self.scalar(&args[1]);
                let min = b == Builtin::Min;
                let second = if args[0].ty == Some(Type::Scalar(Scalar::F64)) {
                    let cc = if min {
                        FloatCC::LessThan
                    } else {
                        FloatCC::GreaterThan
                    };
                    let better = self.b.ins().fcmp(cc, y, x);
                    // Con un solo NaN vale l'altro numero.
                    let nan = self.b.ins().fcmp(FloatCC::Unordered, x, x);
                    self.b.ins().bor(better, nan)
                } else {
                    let cc = if min {
                        IntCC::SignedLessThan
                    } else {
                        IntCC::SignedGreaterThan
                    };
                    self.b.ins().icmp(cc, y, x)
                };
                vec![self.b.ins().select(second, y, x)]
            }
            Builtin::ToF64 => {
                let v = self.scalar(&args[0]);
                vec![self.b.ins().fcvt_from_sint(types::F64, v)]
            }
            Builtin::ToI64 => {
                let v = self.scalar(&args[0]);
                // Confronti ordinati: un NaN li fa fallire entrambi.
                let limit = 9_223_372_036_854_775_808.0;
                let low = self.b.ins().f64const(-limit);
                let high = self.b.ins().f64const(limit);
                let ge = self.b.ins().fcmp(FloatCC::GreaterThanOrEqual, v, low);
                let lt = self.b.ins().fcmp(FloatCC::LessThan, v, high);
                let ok = self.b.ins().band(ge, lt);
                let bad = self.b.ins().bxor_imm_u(ok, 1);
                self.trap_if(bad, T_CONVERSION, e.pos);
                vec![self.b.ins().fcvt_to_sint_sat(types::I64, v)]
            }
        }
    }
}
