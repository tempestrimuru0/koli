//! Traduzione meccanica del CLIF di `codegen.rs` in testo di LLVM IR. I blocchi
//! restano gli stessi e i loro parametri diventano `phi`. Ciò che CLIF non dice
//! (quali `i64` sono puntatori, somme senza overflow, scelte imprevedibili) viene
//! da `codegen::Hints` e dalle firme di koli.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::fmt::Write;

use cranelift::codegen::dominator_tree::DominatorTree;
use cranelift::codegen::flowgraph::ControlFlowGraph;
use cranelift::codegen::ir::condcodes::{FloatCC, IntCC};
use cranelift::codegen::ir::{
    self, types, Block, BlockCall, ExternalName, InstructionData, Opcode, Value,
};

use cranelift_module::{Linkage, Module};

use crate::check::TProgram;
use crate::codegen::{self, Hints};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Ty {
    I8,
    I16,
    I32,
    I64,
    F64,
    Ptr,
}

impl Ty {
    fn ir(self) -> &'static str {
        match self {
            Ty::I8 => "i8",
            Ty::I16 => "i16",
            Ty::I32 => "i32",
            Ty::I64 => "i64",
            Ty::F64 => "double",
            Ty::Ptr => "ptr",
        }
    }

    fn of(t: ir::Type) -> Result<Ty, String> {
        Ok(match t {
            types::I8 => Ty::I8,
            types::I16 => Ty::I16,
            types::I32 => Ty::I32,
            types::I64 => Ty::I64,
            types::F64 => Ty::F64,
            _ => return Err(format!("translator: CLIF type {t} not covered")),
        })
    }

    fn named(s: &str) -> Ty {
        match s {
            "ptr" => Ty::Ptr,
            "double" => Ty::F64,
            _ => Ty::I64,
        }
    }
}

/// Su Linux un riquadro della pila più grande di una pagina va toccato pagina per
/// pagina, o salterebbe la guardia; su Windows ci pensa LLVM con `__chkstk`.
const PROBE: &str = if cfg!(windows) {
    ""
} else {
    "\"probe-stack\"=\"inline-asm\" "
};

/// Parametri e ritorni di una funzione in LLVM.
struct Sig {
    params: Vec<(Ty, &'static str)>,
    returns: Vec<Ty>,
    /// La convenzione di chiamata, con lo spazio dopo; vuota è quella di sistema.
    cc: &'static str,
}

/// Il nome del tipo restituito da una funzione con quei valori.
fn returned(r: &[Ty]) -> String {
    match r {
        [] => "void".into(),
        [one] => one.ir().into(),
        _ => format!(
            "{{ {} }}",
            r.iter().map(|t| t.ir()).collect::<Vec<_>>().join(", ")
        ),
    }
}

fn signatures(p: &TProgram) -> Result<HashMap<String, Sig>, String> {
    let mut out = HashMap::new();
    for (name, _, ret, params, _) in super::runtime() {
        let returns = match ret.rsplit(' ').next() {
            Some("void") | None => Vec::new(),
            Some(t) => vec![Ty::named(t)],
        };
        let params = params
            .split(", ")
            .filter(|s| !s.is_empty())
            .map(|s| (Ty::named(s.split(' ').next().expect("tipo")), ""))
            .collect();
        out.insert(
            name.to_string(),
            Sig {
                params,
                returns,
                cc: "",
            },
        );
    }
    for (i, f) in p.funcs.iter().enumerate() {
        let (params, returns) = codegen::abi(p, f);
        let ty = |t, is| if is { Ok(Ty::Ptr) } else { Ty::of(t) };
        let params = params
            .into_iter()
            // `noalias` solo sui parametri array: un proprietario per contenitore,
            // e chi cambia sta da solo nell'istruzione.
            .map(|(t, is, array)| Ok((ty(t, is)?, if array { " noalias" } else { "" })))
            .collect::<Result<_, String>>()?;
        let returns = returns
            .into_iter()
            .map(|(t, is)| ty(t, is))
            .collect::<Result<_, String>>()?;
        out.insert(
            format!("f{i}"),
            Sig {
                params,
                returns,
                cc: "fastcc ",
            },
        );
    }
    Ok(out)
}

/// Con `exe` il modulo è quello di un eseguibile: letterali e tabella dei tipi sono
/// simboli, e niente contiene un indirizzo di questo processo.
pub(super) fn program(p: &TProgram, opt: bool, exe: bool) -> Result<String, String> {
    let lowered = codegen::lower(p, opt, exe);
    let declarations = lowered.module.declarations();
    let names: HashMap<u32, String> = declarations
        .get_functions()
        .map(|(id, decl)| (id.as_u32(), decl.linkage_name(id).into_owned()))
        .collect();
    let imports: HashSet<u32> = declarations
        .get_data_objects()
        .filter(|(_, decl)| decl.linkage == Linkage::Import)
        .map(|(id, _)| id.as_u32())
        .collect();
    let symbols = Symbols {
        functions: &names,
        imports: &imports,
    };
    let mut sigs = signatures(p)?;
    if opt {
        for (i, f) in p.funcs.iter().enumerate() {
            // In una ricorsione ad albero ogni chiamata salva i registri del chiamante,
            // quasi sempre per niente: con questa convenzione li salva chi chiama, e
            // solo quelli che gli servono. È tutta interna al modulo. Con una chiamata
            // sola resta di norma un ciclo, che chi chiama dovrebbe pagare. Con molti
            // parametri gli ultimi starebbero nei registri di chi verifica lo stack.
            if f.params <= 8 && codegen::self_calls(f, i) > 1 {
                sigs.get_mut(&format!("f{i}")).expect("firma").cc = "preserve_nonecc ";
            }
        }
    }
    for (name, _, _) in &lowered.functions {
        // Una gemella ha la firma della sua funzione.
        if let Some(i) = name.strip_prefix('t') {
            let of = &sigs[&format!("f{i}")];
            let twin = Sig {
                params: of.params.clone(),
                returns: of.returns.clone(),
                cc: of.cc,
            };
            sigs.insert(name.clone(), twin);
        }
        if name.starts_with('p') {
            sigs.insert(
                name.clone(),
                Sig {
                    params: vec![(Ty::I64, ""), (Ty::I64, ""), (Ty::Ptr, " noalias")],
                    returns: Vec::new(),
                    cc: "",
                },
            );
        }
    }
    let mut out = String::new();
    // Le liste di scope citate, numerate nell'ordine in cui servono.
    let mut lists = Lists::default();
    // I letterali: blocchi immortali.
    for (id, align, bytes) in lowered.module.literals() {
        let text: String = bytes.iter().map(|b| format!("\\{b:02X}")).collect();
        let _ = writeln!(
            out,
            "@d{id} = private unnamed_addr constant [{} x i8] c\"{text}\", align {align}",
            bytes.len()
        );
    }
    for (i, (name, func, hints)) in lowered.functions.iter().enumerate() {
        let calls = match p.funcs.get(i) {
            Some(f) if opt => codegen::self_calls(f, i),
            _ => 0,
        };
        let copies = copies(func, calls);
        // La copia `k` chiama la successiva, e l'ultima la funzione.
        let copy = |k: usize| match k {
            0 => name.clone(),
            k => format!("{name}.{k}"),
        };
        for k in 0..=copies {
            let mut t = Translation::new(func, hints, &sigs[name], &sigs, &symbols)?;
            if opt {
                t.find_checked();
            }
            t.lists = std::mem::take(&mut lists);
            if copies > 0 {
                t.next_copy = Some((name, copy(if k < copies { k + 1 } else { 0 })));
            }
            // `main` gira una volta sola, se nessuno la chiama.
            t.once = opt && i == p.main && !p.funcs.iter().any(|f| codegen::calls(&f.body, i));
            let attributes = if k > 0 { "alwaysinline " } else { "" };
            lists = t.function(&copy(k), attributes, &mut out)?;
        }
    }
    let _ = write!(
        out,
        "define void @entry() nounwind {{\n  call {}void @f{}()\n  ret void\n}}\n\
         !0 = !{{!\"branch_weights\", i32 1, i32 1048575}}\n!1 = !{{}}\n\
         !2 = !{{!\"branch_weights\", i32 1048575, i32 1}}\n",
        sigs[&format!("f{}", p.main)].cc,
        p.main
    );
    lists.write(&mut out);
    // In `koli run` il codice contiene indirizzi di letterali e descrittori: vivono
    // quanto il processo.
    std::mem::forget(lowered);
    Ok(out)
}

/// Come si chiamano le funzioni, e quali dati vengono da fuori.
struct Symbols<'a> {
    functions: &'a HashMap<u32, String>,
    imports: &'a HashSet<u32>,
}

/// Istruzioni che le copie di una funzione ricorsiva possono aggiungere.
const COPIES_SIZE: usize = 1000;
const COPIES_MAX: u32 = 4;

/// Righe di IR oltre le quali ottimizzare codice che gira una volta sola costa più
/// di quanto renda: il tempo di LLVM cresce più della lunghezza della funzione.
const HUGE: usize = 15_000;

/// Quante volte integrare in sé stessa una funzione con `calls` chiamate a sé.
fn copies(f: &ir::Function, calls: usize) -> usize {
    if calls == 0 {
        return 0;
    }
    let size = f
        .layout
        .blocks()
        .flat_map(|b| f.layout.block_insts(b))
        .filter(|&i| f.dfg.insts[i].opcode() != Opcode::Iconst)
        .count();
    let mut total = 0;
    for k in 1..=COPIES_MAX {
        total += size * calls.saturating_pow(k);
        if total > COPIES_SIZE {
            return k as usize - 1;
        }
    }
    COPIES_MAX as usize
}

/// Numeri dei nodi di metadati: il dominio, gli scope e le liste.
const DOMAIN: u32 = 999_999;
const SCOPE: u32 = 1_000_000;
const LIST: u32 = 2_000_000;

#[derive(Default)]
struct Lists {
    ids: HashMap<Vec<u32>, u32>,
    all: Vec<Vec<u32>>,
}

impl Lists {
    /// Il riferimento alla lista di quegli scope.
    fn node(&mut self, scopes: &[u32]) -> String {
        let n = *self.ids.entry(scopes.to_vec()).or_insert_with(|| {
            self.all.push(scopes.to_vec());
            self.all.len() as u32 - 1
        });
        format!("!{}", LIST + n)
    }

    fn write(&self, out: &mut String) {
        if self.all.is_empty() {
            return;
        }
        let _ = writeln!(out, "!{DOMAIN} = distinct !{{!{DOMAIN}}}");
        let scopes: BTreeSet<u32> = self.all.iter().flatten().copied().collect();
        for k in scopes {
            let id = SCOPE + k;
            let _ = writeln!(out, "!{id} = distinct !{{!{id}, !{DOMAIN}}}");
        }
        for (n, list) in self.all.iter().enumerate() {
            let items: Vec<String> = list.iter().map(|k| format!("!{}", SCOPE + k)).collect();
            let _ = writeln!(out, "!{} = !{{{}}}", LIST + n as u32, items.join(", "));
        }
    }
}

/// Vero se `v`, passando da un parametro di blocco all'altro, torna a essere uno di
/// `args`: un contatore.
fn reaches(flows: &HashMap<Value, Vec<Value>>, v: Value, args: &[Value]) -> bool {
    let mut seen = HashSet::from([v]);
    let mut todo = vec![v];
    while let Some(v) = todo.pop() {
        for &p in flows.get(&v).into_iter().flatten() {
            if args.contains(&p) {
                return true;
            }
            if seen.insert(p) {
                todo.push(p);
            }
        }
    }
    false
}

struct Translation<'a> {
    lists: Lists,
    /// In una copia: la funzione e il nome da chiamare al suo posto.
    next_copy: Option<(&'a str, String)>,
    /// La funzione gira al massimo una volta.
    once: bool,
    f: &'a ir::Function,
    hints: Hints,
    /// La firma della funzione in traduzione.
    sig: &'a Sig,
    sigs: &'a HashMap<String, Sig>,
    symbols: &'a Symbols<'a>,
    /// Il blocco in traduzione.
    here: Block,
    dominators: DominatorTree,
    /// Somme e differenze controllate da riscrivere, con il blocco dove si va quando
    /// il controllo è passato.
    checked: HashMap<Value, Block>,
    /// L'inverso di `checked`: un blocco finisce con un salto solo.
    after: HashMap<Block, Value>,
    /// Blocchi raggiungibili, nell'ordine del CLIF.
    blocks: Vec<Block>,
    types: HashMap<Value, Ty>,
    /// Valori scritti direttamente al posto del nome.
    consts: HashMap<Value, String>,
    /// `phi` di ogni blocco: per ogni arco entrante, blocco di partenza e valori.
    incoming: HashMap<Block, Vec<(String, Vec<String>)>>,
    body: String,
    next: usize,
    /// Blocchi di passaggio del blocco in traduzione: etichetta e destinazione.
    detours: Vec<(String, Block)>,
}

impl<'a> Translation<'a> {
    fn new(
        f: &'a ir::Function,
        hints: &Hints,
        sig: &'a Sig,
        sigs: &'a HashMap<String, Sig>,
        symbols: &'a Symbols<'a>,
    ) -> Result<Self, String> {
        let real = |s: &HashSet<Value>| s.iter().map(|&v| f.dfg.resolve_aliases(v)).collect();
        let hints = Hints {
            ptr: real(&hints.ptr),
            nsw: real(&hints.nsw),
            unpredictable: real(&hints.unpredictable),
            tags: hints
                .tags
                .iter()
                .map(|(&v, &tag)| (f.dfg.resolve_aliases(v), tag))
                .collect(),
            sets: hints.sets.clone(),
            decls: hints.decls.clone(),
        };
        let mut t = Translation {
            lists: Lists::default(),
            next_copy: None,
            once: false,
            f,
            hints,
            sig,
            sigs,
            symbols,
            here: f.layout.entry_block().expect("ingresso"),
            dominators: DominatorTree::new(),
            checked: HashMap::new(),
            after: HashMap::new(),
            blocks: Vec::new(),
            types: HashMap::new(),
            consts: HashMap::new(),
            incoming: HashMap::new(),
            body: String::new(),
            next: 0,
            detours: Vec::new(),
        };
        t.reachable();
        t.values()?;
        Ok(t)
    }

    fn reachable(&mut self) {
        let entry = self.f.layout.entry_block().expect("ingresso");
        let mut seen = HashSet::from([entry]);
        let mut stack = vec![entry];
        while let Some(b) = stack.pop() {
            let Some(last) = self.f.layout.last_inst(b) else {
                continue;
            };
            for to in self.targets(last) {
                let block = to.block(&self.f.dfg.value_lists);
                if seen.insert(block) {
                    stack.push(block);
                }
            }
        }
        self.blocks = self
            .f
            .layout
            .blocks()
            .filter(|b| seen.contains(b))
            .collect();
    }

    /// Le somme e differenze il cui controllo salta subito. Dove il salto è andato bene
    /// il valore si riscrive `add nsw`: LLVM ne ricava di più che dal risultato di
    /// `with.overflow`, e porta fuori dai cicli i controlli su valori fermi.
    ///
    /// Restano come sono i prodotti (gli indici dei cicli si moltiplicano) e i conti con
    /// una costante su contatori e celle di memoria: lì `x + 1` e il salto sull'overflow
    /// sono due istruzioni, un confronto con il massimo ne vuole tre e un registro.
    fn find_checked(&mut self) {
        let mut stored = HashSet::new();
        // Per ogni valore, i parametri di blocco che lo ricevono.
        let mut flows: HashMap<Value, Vec<Value>> = HashMap::new();
        for &b in &self.blocks {
            for inst in self.f.layout.block_insts(b) {
                if self.f.dfg.insts[inst].opcode() == Opcode::Store {
                    stored.insert(self.resolve(self.f.dfg.inst_args(inst)[0]));
                }
                for to in self.targets(inst) {
                    let params = self.f.dfg.block_params(to.block(&self.f.dfg.value_lists));
                    for (a, &p) in self.args(to).into_iter().zip(params) {
                        flows.entry(a).or_default().push(p);
                    }
                }
            }
        }
        let flow = ControlFlowGraph::with_function(self.f);
        self.dominators = DominatorTree::with_function(self.f, &flow);
        for &b in &self.blocks {
            let last = self.f.layout.last_inst(b).expect("blocco chiuso");
            let InstructionData::Brif { arg, blocks, .. } = self.f.dfg.insts[last] else {
                continue;
            };
            let arg = self.resolve(arg);
            let Some(inst) = self.f.dfg.value_def(arg).inst() else {
                continue;
            };
            if !matches!(
                self.f.dfg.insts[inst].opcode(),
                Opcode::SaddOverflow | Opcode::SsubOverflow
            ) {
                continue;
            }
            let results = self.f.dfg.inst_results(inst);
            let ok = blocks[1].block(&self.f.dfg.value_lists);
            // Con un altro ingresso, in `ok` il controllo potrebbe non essere passato.
            if results[1] != arg || flow.pred_iter(ok).count() != 1 {
                continue;
            }
            let args: Vec<Value> = self
                .f
                .dfg
                .inst_args(inst)
                .iter()
                .map(|&a| self.resolve(a))
                .collect();
            let constant = args.iter().any(|a| self.consts.contains_key(a));
            if constant && (stored.contains(&results[0]) || reaches(&flows, results[0], &args)) {
                continue;
            }
            self.checked.insert(results[0], ok);
            self.after.insert(ok, results[0]);
        }
    }

    /// Ricalcola senza overflow, all'inizio di `b`, ciò che si è appena controllato.
    fn passed(&mut self, b: Block) {
        let Some(&v) = self.after.get(&b) else {
            return;
        };
        let inst = self.f.dfg.value_def(v).inst().expect("una somma");
        let args = self.f.dfg.inst_args(inst).to_vec();
        let code = if self.f.dfg.insts[inst].opcode() == Opcode::SaddOverflow {
            "add"
        } else {
            "sub"
        };
        let x = self.get(args[0], Ty::I64);
        let y = self.get(args[1], Ty::I64);
        self.line(format!("%{v}.n = {code} nsw i64 {x}, {y}"));
    }

    fn targets(&self, inst: ir::Inst) -> Vec<BlockCall> {
        match &self.f.dfg.insts[inst] {
            InstructionData::Jump { destination, .. } => vec![*destination],
            InstructionData::Brif { blocks, .. } => blocks.to_vec(),
            InstructionData::BranchTable { table, .. } => {
                let t = &self.f.dfg.jump_tables[*table];
                let mut v = vec![t.default_block()];
                v.extend_from_slice(t.as_slice());
                v
            }
            _ => Vec::new(),
        }
    }

    fn resolve(&self, v: Value) -> Value {
        self.f.dfg.resolve_aliases(v)
    }

    fn args(&self, to: BlockCall) -> Vec<Value> {
        to.args(&self.f.dfg.value_lists)
            .map(|a| match a {
                ir::BlockArg::Value(v) => self.resolve(v),
                _ => unreachable!("`codegen` non usa le eccezioni"),
            })
            .collect()
    }

    /// La funzione chiamata da un riferimento.
    fn callee(&self, r: ir::FuncRef) -> Result<&'a str, String> {
        let ExternalName::User(n) = self.f.dfg.ext_funcs[r].name else {
            return Err("translator: call without a name".into());
        };
        let index = self.f.params.user_named_funcs()[n].index;
        Ok(&self.symbols.functions[&index])
    }

    /// Il numero del dato a cui si riferisce un `symbol_value`.
    fn data(&self, gv: ir::GlobalValue) -> Result<u32, String> {
        if let ir::GlobalValueData::Symbol {
            name: ExternalName::User(n),
            ..
        } = self.f.global_values[gv]
        {
            return Ok(self.f.params.user_named_funcs()[n].index);
        }
        Err("translator: global value without a symbol".into())
    }

    /// Il tipo LLVM di ogni valore. Un puntatore si propaga per somme e `phi`.
    fn values(&mut self) -> Result<(), String> {
        for &b in &self.blocks {
            for &v in self.f.dfg.block_params(b) {
                self.types.insert(v, Ty::of(self.f.dfg.value_type(v))?);
            }
            for inst in self.f.layout.block_insts(b) {
                for &v in self.f.dfg.inst_results(inst) {
                    self.types.insert(v, Ty::of(self.f.dfg.value_type(v))?);
                }
                match &self.f.dfg.insts[inst] {
                    InstructionData::UnaryImm { imm, .. } => {
                        let v = self.f.dfg.first_result(inst);
                        self.consts.insert(v, imm.bits().to_string());
                    }
                    InstructionData::UnaryIeee64 { imm, .. } => {
                        let v = self.f.dfg.first_result(inst);
                        self.consts.insert(v, format!("0x{:016X}", imm.bits()));
                    }
                    InstructionData::FuncAddr { func_ref, .. } => {
                        let v = self.f.dfg.first_result(inst);
                        let name = self.callee(*func_ref)?;
                        self.consts.insert(v, format!("@{name}"));
                        self.types.insert(v, Ty::Ptr);
                    }
                    InstructionData::UnaryGlobalValue { global_value, .. } => {
                        let id = self.data(*global_value)?;
                        if !self.symbols.imports.contains(&id) {
                            let v = self.f.dfg.first_result(inst);
                            self.consts
                                .insert(v, format!("ptrtoint (ptr @d{id} to i64)"));
                        }
                    }
                    InstructionData::StackAddr { .. } => {
                        self.types.insert(self.f.dfg.first_result(inst), Ty::Ptr);
                    }
                    InstructionData::Call { func_ref, .. } => {
                        let sig = &self.sigs[self.callee(*func_ref)?];
                        for (&v, &t) in self.f.dfg.inst_results(inst).iter().zip(&sig.returns) {
                            self.types.insert(v, t);
                        }
                    }
                    _ => {}
                }
            }
        }
        // I parametri d'ingresso hanno i tipi della firma.
        let entry = self.f.dfg.block_params(self.blocks[0]);
        if entry.len() != self.sig.params.len() {
            return Err("translator: parameters differ from the signature".into());
        }
        for (&v, &(t, _)) in entry.iter().zip(&self.sig.params) {
            self.types.insert(v, t);
        }
        for &v in &self.hints.ptr {
            self.types.insert(v, Ty::Ptr);
        }
        loop {
            let mut changed = false;
            let mut mark = |types: &mut HashMap<Value, Ty>, v: Value| {
                if types.insert(v, Ty::Ptr) != Some(Ty::Ptr) {
                    changed = true;
                }
            };
            for &b in &self.blocks {
                for inst in self.f.layout.block_insts(b) {
                    let data = &self.f.dfg.insts[inst];
                    if data.opcode() == Opcode::Iadd {
                        let ptr = self
                            .f
                            .dfg
                            .inst_args(inst)
                            .iter()
                            .any(|&a| self.types.get(&self.resolve(a)) == Some(&Ty::Ptr));
                        if ptr {
                            mark(&mut self.types, self.f.dfg.first_result(inst));
                        }
                    }
                    for to in self.targets(inst) {
                        let params = self.f.dfg.block_params(to.block(&self.f.dfg.value_lists));
                        for (a, &p) in self.args(to).into_iter().zip(params) {
                            if self.types.get(&a) == Some(&Ty::Ptr) {
                                mark(&mut self.types, p);
                            }
                        }
                    }
                }
            }
            if !changed {
                return Ok(());
            }
        }
    }

    fn line(&mut self, s: impl AsRef<str>) {
        self.body.push_str("  ");
        self.body.push_str(s.as_ref());
        self.body.push('\n');
    }

    fn temp(&mut self, s: impl AsRef<str>) -> String {
        let name = format!("%t{}", self.next);
        self.next += 1;
        self.line(format!("{name} = {}", s.as_ref()));
        name
    }

    fn ty(&self, v: Value) -> Ty {
        self.types[&self.resolve(v)]
    }

    /// Il valore con il tipo richiesto, convertendolo qui se serve.
    fn get(&mut self, v: Value, want: Ty) -> String {
        let v = self.resolve(v);
        let have = self.types[&v];
        let constant = self.consts.get(&v).cloned();
        let text = constant
            .clone()
            .unwrap_or_else(|| match self.checked.get(&v) {
                // Solo dove il controllo è passato: sull'altro ramo il valore non esiste.
                Some(&ok) if self.dominators.block_dominates(ok, self.here) => format!("%{v}.n"),
                _ => format!("%{v}"),
            });
        if have == want {
            return text;
        }
        let op = match (have, want) {
            (Ty::I64, Ty::Ptr) => "inttoptr",
            (Ty::Ptr, Ty::I64) => "ptrtoint",
            (Ty::F64, _) | (_, Ty::F64) => "bitcast",
            (a, b) if (a as u8) < (b as u8) => "zext",
            _ => "trunc",
        };
        // Di una costante basta l'espressione, che LLVM calcola da sé.
        match (constant, op) {
            (Some(c), "inttoptr" | "ptrtoint") => {
                format!("{op} ({} {c} to {})", have.ir(), want.ir())
            }
            (Some(c), "zext" | "trunc") => c,
            _ => self.temp(format!("{op} {} {text} to {}", have.ir(), want.ir())),
        }
    }

    /// Un arco verso `to`: ricorda i valori per i suoi `phi`.
    fn edge(&mut self, from: &str, to: BlockCall) -> String {
        let block = to.block(&self.f.dfg.value_lists);
        let params = self.f.dfg.block_params(block).to_vec();
        let mut values = Vec::new();
        for (a, p) in self.args(to).into_iter().zip(params) {
            let want = self.ty(p);
            values.push(self.get(a, want));
        }
        let into = self.incoming.entry(block).or_default();
        // LLVM vuole una voce del `phi` per ogni arco, e archi dallo stesso blocco
        // devono portare gli stessi valori: se no, uno passa da un blocco suo.
        if into.iter().any(|(f, v)| f == from && *v != values) {
            let label = format!("e{}", self.next);
            self.next += 1;
            into.push((label.clone(), values));
            self.detours.push((label.clone(), block));
            return format!("label %{label}");
        }
        into.push((from.into(), values));
        format!("label %{block}")
    }

    /// Vero se un salto torna a un blocco che domina la partenza.
    fn has_loop(&self) -> bool {
        self.blocks.iter().any(|&b| {
            self.f.layout.block_insts(b).any(|inst| {
                self.targets(inst).into_iter().any(|to| {
                    let to = to.block(&self.f.dfg.value_lists);
                    self.dominators.block_dominates(to, b)
                })
            })
        })
    }

    fn function(mut self, name: &str, attributes: &str, out: &mut String) -> Result<Lists, String> {
        let sig = self.sig;
        let entry = self.blocks[0];
        let params = self.f.dfg.block_params(entry).to_vec();
        let header: Vec<String> = params
            .iter()
            .zip(&sig.params)
            .map(|(v, &(t, attributes))| format!("{}{attributes} %{v}", t.ir()))
            .collect();
        let mut texts = Vec::new();
        for b in self.blocks.clone() {
            self.body.clear();
            if b == entry {
                for (slot, data) in self.f.sized_stack_slots.iter() {
                    self.line(format!("%{slot} = alloca [{} x i8], align 8", data.size));
                }
            }
            self.here = b;
            self.passed(b);
            for inst in self.f.layout.block_insts(b) {
                self.inst(b, inst)?;
            }
            for (label, to) in std::mem::take(&mut self.detours) {
                let _ = writeln!(self.body, "{label}:\n  br label %{to}");
            }
            texts.push((b, std::mem::take(&mut self.body)));
        }
        let lines = || texts.iter().map(|(_, t)| t.lines().count()).sum::<usize>();
        let attributes = if self.once && lines() > HUGE && !self.has_loop() {
            "noinline optnone "
        } else {
            attributes
        };
        let _ = writeln!(
            out,
            "define internal {}{} @{name}({}) nounwind {PROBE}{attributes}{{",
            sig.cc,
            returned(&sig.returns),
            header.join(", ")
        );
        for (b, text) in texts {
            let _ = writeln!(out, "{b}:");
            if b != entry {
                for (k, &p) in self.f.dfg.block_params(b).iter().enumerate() {
                    let from: Vec<String> = self.incoming[&b]
                        .iter()
                        .map(|(label, v)| format!("[ {}, %{label} ]", v[k]))
                        .collect();
                    let _ = writeln!(
                        out,
                        "  %{p} = phi {} {}",
                        self.types[&p].ir(),
                        from.join(", ")
                    );
                }
            }
            out.push_str(&text);
        }
        out.push_str("}\n");
        Ok(self.lists)
    }

    /// Se `v` è `x * k` con `k` costante positiva, dà `x` e `k`.
    fn scaled(&self, v: Value) -> Option<(Value, i64)> {
        let inst = self.f.dfg.value_def(self.resolve(v)).inst()?;
        if self.f.dfg.insts[inst].opcode() != Opcode::Imul {
            return None;
        }
        let args = self.f.dfg.inst_args(inst);
        let k = self.consts.get(&self.resolve(args[1]))?.parse().ok()?;
        (k > 0).then_some((args[0], k))
    }

    /// I metadati di alias di un accesso a `address`, anche a un suo campo.
    fn alias(&mut self, address: Value) -> String {
        let mut v = self.resolve(address);
        let tag = loop {
            if let Some(&tag) = self.hints.tags.get(&v) {
                break tag;
            }
            // Un campo: l'indirizzo dell'elemento più una costante.
            let Some(inst) = self.f.dfg.value_def(v).inst() else {
                return String::new();
            };
            let args = self.f.dfg.inst_args(inst);
            if self.f.dfg.insts[inst].opcode() != Opcode::Iadd
                || !self.consts.contains_key(&self.resolve(args[1]))
            {
                return String::new();
            }
            v = self.resolve(args[0]);
        };
        let open = &self.hints.sets[tag.set as usize];
        let others: Vec<u32> = open
            .iter()
            .copied()
            .filter(|&s| Some(s) != tag.own)
            .collect();
        let mut out = String::new();
        if let Some(own) = tag.own {
            let _ = write!(out, ", !alias.scope {}", self.lists.node(&[own]));
        }
        if !others.is_empty() {
            let _ = write!(out, ", !noalias {}", self.lists.node(&others));
        }
        out
    }

    /// `ptr` + `offset` byte.
    fn at(&mut self, addr: Value, offset: i32) -> String {
        let base = self.get(addr, Ty::Ptr);
        if offset == 0 {
            base
        } else {
            self.temp(format!(
                "getelementptr inbounds i8, ptr {base}, i64 {offset}"
            ))
        }
    }

    fn inst(&mut self, block: Block, inst: ir::Inst) -> Result<(), String> {
        let dfg = &self.f.dfg;
        let data = dfg.insts[inst];
        let op = data.opcode();
        let args: Vec<Value> = dfg.inst_args(inst).to_vec();
        let results: Vec<Value> = dfg.inst_results(inst).to_vec();
        let uncovered = || Err(format!("translator: instruction {op} not covered"));
        let r = results.first().copied();
        let name = r.map_or(String::new(), |v| format!("%{v}"));
        let flag = |me: &Self| {
            if r.is_some_and(|v| me.hints.nsw.contains(&v)) {
                " nsw"
            } else {
                ""
            }
        };
        match data {
            // Le costanti si scrivono dove si usano.
            InstructionData::UnaryImm { .. } if op == Opcode::Iconst => {}
            InstructionData::UnaryIeee64 { .. } | InstructionData::FuncAddr { .. } => {}
            InstructionData::UnaryGlobalValue { global_value, .. } => {
                // Un dato di fuori è la tabella dei tipi: il programma base ne mette
                // l'indirizzo in un posto, da cui si legge.
                if self.symbols.imports.contains(&self.data(global_value)?) {
                    self.line(format!("{name} = load i64, ptr @koli_types"));
                }
            }
            InstructionData::Binary { .. }
                if !matches!(
                    op,
                    Opcode::SaddOverflow | Opcode::SsubOverflow | Opcode::SmulOverflow
                ) =>
            {
                let t = self.ty(r.expect("risultato"));
                if op == Opcode::Iadd && t == Ty::Ptr {
                    // Il puntatore è di norma il primo; se non è segnato nessuno dei
                    // due (il risultato è segnato ma non gli addendi), è ancora il primo.
                    let (p, o) = if self.ty(args[1]) == Ty::Ptr {
                        (args[1], args[0])
                    } else {
                        (args[0], args[1])
                    };
                    // Con l'indice separato dalla misura dell'elemento LLVM riconosce
                    // lo stesso elemento da un giro all'altro; con un `shl` non riesce.
                    let (element, o) = match self.scaled(o) {
                        Some((index, size)) => (format!("[{size} x i8]"), index),
                        None => ("i8".to_string(), o),
                    };
                    let p = self.get(p, Ty::Ptr);
                    let o = self.get(o, Ty::I64);
                    // Elementi, campi e slot: sempre in avanti e dentro il blocco.
                    self.line(format!(
                        "{name} = getelementptr inbounds nuw {element}, ptr {p}, i64 {o}"
                    ));
                    return Ok(());
                }
                let code = match op {
                    Opcode::Iadd => "add",
                    Opcode::Isub => "sub",
                    Opcode::Imul => "mul",
                    Opcode::Sdiv => "sdiv",
                    Opcode::Srem => "srem",
                    Opcode::Udiv => "udiv",
                    Opcode::Urem => "urem",
                    Opcode::Band => "and",
                    Opcode::Bor => "or",
                    Opcode::Bxor => "xor",
                    Opcode::Ishl => "shl",
                    Opcode::Sshr => "ashr",
                    Opcode::Ushr => "lshr",
                    Opcode::Fadd => "fadd",
                    Opcode::Fsub => "fsub",
                    Opcode::Fmul => "fmul",
                    Opcode::Fdiv => "fdiv",
                    _ => return uncovered(),
                };
                let flag = flag(self);
                let a = self.get(args[0], t);
                let mut b = self.get(args[1], t);
                if matches!(op, Opcode::Ishl | Opcode::Sshr | Opcode::Ushr) {
                    // Cranelift prende lo spostamento modulo la larghezza.
                    let mask = match t {
                        Ty::I8 => 7,
                        Ty::I16 => 15,
                        Ty::I32 => 31,
                        _ => 63,
                    };
                    b = match b.parse::<i64>() {
                        Ok(k) => (k & mask).to_string(),
                        Err(_) => self.temp(format!("and {} {b}, {mask}", t.ir())),
                    };
                }
                self.line(format!("{name} = {code}{flag} {} {a}, {b}", t.ir()));
            }
            InstructionData::Unary { arg, .. } => {
                let t = self.ty(r.expect("risultato"));
                let from = self.ty(arg);
                match op {
                    Opcode::Ineg => {
                        let a = self.get(arg, t);
                        self.line(format!("{name} = sub {} 0, {a}", t.ir()));
                    }
                    Opcode::Sqrt | Opcode::Fabs => {
                        let code = if op == Opcode::Sqrt { "sqrt" } else { "fabs" };
                        let a = self.get(arg, Ty::F64);
                        self.line(format!("{name} = call double @llvm.{code}.f64(double {a})"));
                    }
                    Opcode::Fneg => {
                        let a = self.get(arg, t);
                        self.line(format!("{name} = fneg double {a}"));
                    }
                    Opcode::Uextend | Opcode::Ireduce | Opcode::FcvtFromSint => {
                        let code = match op {
                            Opcode::Uextend => "zext",
                            Opcode::Ireduce => "trunc",
                            _ => "sitofp",
                        };
                        let a = self.get(arg, from);
                        self.line(format!("{name} = {code} {} {a} to {}", from.ir(), t.ir()));
                    }
                    Opcode::FcvtToSintSat => {
                        let a = self.get(arg, Ty::F64);
                        self.line(format!(
                            "{name} = call i64 @llvm.fptosi.sat.i64.f64(double {a})"
                        ));
                    }
                    _ => return uncovered(),
                }
            }
            InstructionData::LoadNoOffset { arg, .. } if op == Opcode::Bitcast => {
                let t = self.ty(r.expect("risultato")).ir();
                let from = self.ty(arg);
                let a = self.get(arg, from);
                self.line(format!("{name} = bitcast {} {a} to {t}", from.ir()));
            }
            InstructionData::IntCompare { cond, .. } => {
                let cc = match cond {
                    IntCC::Equal => "eq",
                    IntCC::NotEqual => "ne",
                    IntCC::SignedLessThan => "slt",
                    IntCC::SignedLessThanOrEqual => "sle",
                    IntCC::SignedGreaterThan => "sgt",
                    IntCC::SignedGreaterThanOrEqual => "sge",
                    IntCC::UnsignedLessThan => "ult",
                    IntCC::UnsignedLessThanOrEqual => "ule",
                    IntCC::UnsignedGreaterThan => "ugt",
                    IntCC::UnsignedGreaterThanOrEqual => "uge",
                };
                let t = self.ty(args[0]);
                let a = self.get(args[0], t);
                let b = self.get(args[1], t);
                let c = self.temp(format!("icmp {cc} {} {a}, {b}", t.ir()));
                self.line(format!("{name} = zext i1 {c} to i8"));
            }
            InstructionData::FloatCompare { cond, .. } => {
                let cc = match cond {
                    FloatCC::Equal => "oeq",
                    FloatCC::NotEqual => "une",
                    FloatCC::LessThan => "olt",
                    FloatCC::LessThanOrEqual => "ole",
                    FloatCC::GreaterThan => "ogt",
                    FloatCC::GreaterThanOrEqual => "oge",
                    FloatCC::Ordered => "ord",
                    FloatCC::Unordered => "uno",
                    FloatCC::OrderedNotEqual => "one",
                    FloatCC::UnorderedOrEqual => "ueq",
                    FloatCC::UnorderedOrLessThan => "ult",
                    FloatCC::UnorderedOrLessThanOrEqual => "ule",
                    FloatCC::UnorderedOrGreaterThan => "ugt",
                    FloatCC::UnorderedOrGreaterThanOrEqual => "uge",
                };
                let a = self.get(args[0], Ty::F64);
                let b = self.get(args[1], Ty::F64);
                let c = self.temp(format!("fcmp {cc} double {a}, {b}"));
                self.line(format!("{name} = zext i1 {c} to i8"));
            }
            InstructionData::Ternary { .. } if op == Opcode::Select => {
                let t = self.ty(r.expect("risultato"));
                let test = self.get(args[0], self.ty(args[0]));
                let width = self.ty(args[0]).ir();
                let c = self.temp(format!("icmp ne {width} {test}, 0"));
                let a = self.get(args[1], t);
                let b = self.get(args[2], t);
                let hint = if r.is_some_and(|v| self.hints.unpredictable.contains(&v)) {
                    ", !unpredictable !1"
                } else {
                    ""
                };
                let t = t.ir();
                self.line(format!("{name} = select i1 {c}, {t} {a}, {t} {b}{hint}"));
            }
            _ if matches!(
                op,
                Opcode::SaddOverflow | Opcode::SsubOverflow | Opcode::SmulOverflow
            ) =>
            {
                let which = match op {
                    Opcode::SaddOverflow => "sadd",
                    Opcode::SsubOverflow => "ssub",
                    _ => "smul",
                };
                let a = self.get(args[0], Ty::I64);
                let b = self.get(args[1], Ty::I64);
                let both = self.temp(format!(
                    "call {{ i64, i1 }} @llvm.{which}.with.overflow.i64(i64 {a}, i64 {b})"
                ));
                self.line(format!("{name} = extractvalue {{ i64, i1 }} {both}, 0"));
                let o = self.temp(format!("extractvalue {{ i64, i1 }} {both}, 1"));
                self.line(format!("%{} = zext i1 {o} to i8", results[1]));
            }
            InstructionData::Load { arg, offset, .. } if op == Opcode::Load => {
                let t = self.ty(r.expect("risultato"));
                let p = self.at(arg, offset.into());
                // La fetta corta legge una parola a un indirizzo qualunque.
                let aligned = data.memflags_data(&self.f.dfg).is_some_and(|m| m.aligned());
                let align = if aligned { "" } else { ", align 1" };
                let alias = self.alias(arg);
                self.line(format!("{name} = load {}, ptr {p}{align}{alias}", t.ir()));
            }
            InstructionData::Store { offset, .. } if op == Opcode::Store => {
                let t = self.ty(args[0]);
                let v = self.get(args[0], t);
                let p = self.at(args[1], offset.into());
                // Un testo corto si accoda a un indirizzo qualunque.
                let aligned = data.memflags_data(&self.f.dfg).is_some_and(|m| m.aligned());
                let align = if aligned { "" } else { ", align 1" };
                let alias = self.alias(args[1]);
                self.line(format!("store {} {v}, ptr {p}{align}{alias}", t.ir()));
            }
            InstructionData::StackAddr {
                stack_slot, offset, ..
            } => {
                let offset = i32::from(offset);
                self.line(format!(
                    "{name} = getelementptr inbounds i8, ptr %{stack_slot}, i64 {offset}"
                ));
            }
            InstructionData::Call { func_ref, .. } => {
                let callee = self.callee(func_ref)?;
                let sig = &self.sigs[callee];
                let mut list = Vec::new();
                for (&a, &(t, _)) in args.iter().zip(&sig.params) {
                    let v = self.get(a, t);
                    list.push(format!("{} {v}", t.ir()));
                }
                let cc = sig.cc;
                let target = match &self.next_copy {
                    Some((of, next)) if *of == callee => next.clone(),
                    _ => callee.to_string(),
                };
                let call = format!(
                    "call {cc}{} @{target}({})",
                    returned(&sig.returns),
                    list.join(", ")
                );
                match results.as_slice() {
                    [] => self.line(call),
                    [one] => self.line(format!("%{one} = {call}")),
                    many => {
                        let all = self.temp(call);
                        let t = returned(&sig.returns);
                        for (i, v) in many.iter().enumerate() {
                            self.line(format!("%{v} = extractvalue {t} {all}, {i}"));
                        }
                    }
                }
            }
            InstructionData::Jump { destination, .. } => {
                let to = self.edge(&block.to_string(), destination);
                self.line(format!("br {to}"));
            }
            InstructionData::Brif { arg, blocks, .. } => {
                let width = self.ty(arg);
                let test = self.get(arg, width);
                let c = self.temp(format!("icmp ne {} {test}, 0", width.ir()));
                let [yes, no] = blocks;
                let (by, bn) = (
                    yes.block(&self.f.dfg.value_lists),
                    no.block(&self.f.dfg.value_lists),
                );
                let weights = match (self.f.layout.is_cold(by), self.f.layout.is_cold(bn)) {
                    (true, false) => ", !prof !0",
                    (false, true) => ", !prof !2",
                    _ => "",
                };
                let here = block.to_string();
                let yes = self.edge(&here, yes);
                let no = self.edge(&here, no);
                self.line(format!("br i1 {c}, {yes}, {no}{weights}"));
            }
            InstructionData::BranchTable { arg, table, .. } => {
                let width = self.ty(arg);
                let x = self.get(arg, width);
                let t = &self.f.dfg.jump_tables[table];
                let (default, cases) = (t.default_block(), t.as_slice().to_vec());
                let here = block.to_string();
                let mut s = format!("switch {} {x}, {} [", width.ir(), self.edge(&here, default));
                for (i, to) in cases.into_iter().enumerate() {
                    let to = self.edge(&here, to);
                    let _ = write!(s, " {} {i}, {to}", width.ir());
                }
                self.line(s + " ]");
            }
            InstructionData::MultiAry { .. } if op == Opcode::Return => {
                let sig = &self.sig.returns;
                match args.as_slice() {
                    [] => self.line("ret void"),
                    [one] => {
                        let v = self.get(*one, sig[0]);
                        self.line(format!("ret {} {v}", sig[0].ir()));
                    }
                    many => {
                        let all = returned(sig);
                        let mut acc = "undef".to_string();
                        for (i, (&a, &t)) in many.iter().zip(sig).enumerate() {
                            let v = self.get(a, t);
                            acc =
                                self.temp(format!("insertvalue {all} {acc}, {} {v}, {i}", t.ir()));
                        }
                        self.line(format!("ret {all} {acc}"));
                    }
                }
            }
            InstructionData::Trap { .. } => self.line("unreachable"),
            // Il posto dove `codegen` apre gli scope di un ciclo.
            InstructionData::NullAry { .. } if op == Opcode::Nop => {
                for scope in self.hints.decls.get(&inst).cloned().unwrap_or_default() {
                    let list = self.lists.node(&[scope]);
                    self.line(format!(
                        "call void @llvm.experimental.noalias.scope.decl(metadata {list})"
                    ));
                }
            }
            _ => return uncovered(),
        }
        Ok(())
    }
}
