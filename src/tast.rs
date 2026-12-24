//! L'albero tipizzato: ciò che `check` produce e `codegen` traduce.

use std::collections::HashMap;

use crate::ast::{BinOp, Scalar};
use crate::check::Wrap;
use crate::diag::Span;

/// Massimo di campi scalari di una struct, contando quelli delle struct interne;
/// un campo array ne vale due.
pub const MAX_FLAT: usize = 256;

/// Parole di `Places`: oltre `MAX_FLAT`, un `T?` o un `T!` aggiunge qualche valore.
const PLACE_WORDS: usize = MAX_FLAT / 64 + 1;

/// Un insieme di posti fra i valori piatti di un parametro.
#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub struct Places([u64; PLACE_WORDS]);

impl Places {
    /// I posti da `from`, per `n`. Quelli che non ci stanno vengono solo da una
    /// struct troppo grande, già segnalata: non si genera codice.
    pub fn span(from: usize, n: usize) -> Places {
        let mut out = Places::default();
        for at in from..from.saturating_add(n).min(PLACE_WORDS * 64) {
            out.0[at / 64] |= 1 << (at % 64);
        }
        out
    }

    pub fn contains(&self, at: usize) -> bool {
        self.0.get(at / 64).is_some_and(|w| w >> (at % 64) & 1 == 1)
    }

    pub fn is_empty(&self) -> bool {
        *self == Places::default()
    }

    /// Questi posti e quelli di `other` spostati avanti di `at`.
    pub fn with(mut self, other: Places, at: usize) -> Places {
        let (words, bits) = (at / 64, at % 64);
        for i in words..PLACE_WORDS {
            self.0[i] |= other.0[i - words] << bits;
            if bits > 0 && i > words {
                self.0[i] |= other.0[i - words - 1] >> (64 - bits);
            }
        }
        self
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub enum Type {
    Scalar(Scalar),
    Str,
    Struct(usize),
    /// L'indice del tipo degli elementi nella tabella `Types`.
    Array(u32),
}

/// I tipi degli elementi di array: ognuno compare una volta sola, quindi due
/// `Type` uguali indicano lo stesso tipo.
#[derive(Default)]
pub struct Types {
    elems: Vec<Type>,
    ids: HashMap<Type, u32>,
}

impl Types {
    pub fn array_of(&mut self, elem: Type) -> Type {
        let next = self.elems.len() as u32;
        let id = *self.ids.entry(elem).or_insert(next);
        if id == next {
            self.elems.push(elem);
        }
        Type::Array(id)
    }

    /// Il tipo degli elementi di un array.
    pub fn elem(&self, id: u32) -> Type {
        self.elems[id as usize]
    }

    /// I tipi degli elementi, nell'ordine dei loro indici.
    pub fn all(&self) -> &[Type] {
        &self.elems
    }
}

/// Un valore di 8 byte della lista piatta di una struct.
#[derive(Clone, Copy, PartialEq)]
pub enum Leaf {
    Scalar(Scalar),
    /// Una `str` occupa due posti: `Str` e `StrTail`.
    Str,
    StrTail,
    /// Un campo array occupa due posti: `Ptr`, con l'indice del tipo, e `Len`.
    Ptr(u32),
    Len,
}

pub struct TStruct {
    pub name: String,
    /// (nome, tipo, primo posto nella lista piatta)
    pub fields: Vec<(String, Type, usize)>,
    /// I valori che compongono una struct, in ordine.
    pub flat: Vec<Leaf>,
    /// Ricorsiva o troppo grande, già segnalata: non se ne controllano più i campi,
    /// che possono essere moltissimi.
    pub broken: bool,
    /// I casi di un `enum`, che non ha `fields`; vuoto per una struct.
    ///
    /// Un valore è la lista piatta `flat`: l'etichetta e poi posti condivisi per
    /// classe (scalari, stringhe, array di ogni tipo di elemento). Un caso usa i
    /// primi posti di ogni classe; quelli che non usa sono sempre vuoti, così
    /// copiare e liberare non dipendono dal caso.
    pub cases: Vec<TCase>,
    /// Per un `T?` o un `T!`, che il compilatore dichiara da sé.
    pub wrapper: Option<(Wrap, Option<Type>)>,
}

pub struct TCase {
    pub name: String,
    /// (nome, tipo, posto nella lista piatta di ogni foglia del tipo)
    pub fields: Vec<(String, Type, Vec<usize>)>,
}

impl TStruct {
    /// Vero se contiene array: allora ha un solo proprietario.
    pub fn has_array(&self) -> bool {
        self.flat.iter().any(|l| matches!(l, Leaf::Ptr(_)))
    }
}

/// Un contenitore è un array, o una struct che ne contiene: ha un solo
/// proprietario. Ogni altro tipo si copia da solo.
pub fn is_container(structs: &[TStruct], t: Type) -> bool {
    match t {
        Type::Array(_) => true,
        Type::Struct(i) => structs[i].has_array(),
        Type::Scalar(_) | Type::Str => false,
    }
}

pub struct TProgram {
    pub types: Types,
    pub structs: Vec<TStruct>,
    pub funcs: Vec<TFunc>,
    pub main: usize,
    pub externs: Vec<TExtern>,
}

/// Una funzione `extern`.
pub struct TExtern {
    /// La funzione che la avvolge, in `funcs`.
    pub func: usize,
    pub library: String,
    /// Il nome senza il modulo: quello del simbolo.
    pub name: String,
    /// `parametri>ritorno`, un codice per tipo, come la legge `foreign`.
    pub signature: String,
}

impl TProgram {
    /// I nomi delle librerie di cui si chiama almeno una funzione.
    pub fn called_libraries(&self) -> std::collections::HashSet<&str> {
        fn expr(e: &TExpr, called: &mut Vec<bool>) {
            if let TKind::Call(f, _) = e.kind {
                called[f] = true;
            }
            e.each_child(&mut |c| expr(c, called));
        }
        fn block(stmts: &[TStmt], called: &mut Vec<bool>) {
            for s in stmts {
                s.each_expr(&mut |e| expr(e, called));
                s.each_block(&mut |b| block(b, called));
            }
        }
        let mut called = vec![false; self.funcs.len()];
        for f in &self.funcs {
            block(&f.body, &mut called);
        }
        self.externs
            .iter()
            .filter(|x| called[x.func])
            .map(|x| x.library.as_str())
            .collect()
    }
}

pub struct TFunc {
    /// I primi `params` elementi di `locals` sono i parametri.
    pub params: usize,
    /// Di ogni parametro, se è `mut`.
    pub muts: Vec<bool>,
    /// Di ogni parametro, se è `own`: la funzione lo libera, se non lo cede.
    pub owns: Vec<bool>,
    /// Di ogni parametro, un bit per ogni valore piatto che la funzione può
    /// cambiare: quelli tornano al chiamante.
    pub changed: Vec<Places>,
    pub locals: Vec<Type>,
    pub ret: Option<Type>,
    pub body: TBlock,
}

pub type TBlock = Vec<TStmt>;

pub enum TStmt {
    /// `let` o `var` che possiede il suo valore.
    Let(usize, TExpr),
    /// `let r = posto`: un prestito, da non liberare.
    Borrow(usize, TExpr),
    Assign {
        var: usize,
        value: TExpr,
        /// Il nome assegnato.
        span: Span,
    },
    /// Scrive in un posto con almeno un passo.
    Store {
        place: Box<Place>,
        value: TExpr,
        /// Gli indici di `posto op= v` calcolati prima, in variabili nascoste.
        hoisted: Vec<(usize, TExpr)>,
    },
    /// Una chiamata senza valore, o un `pop` il cui valore si scarta.
    Call(TExpr),
    If(Vec<(TExpr, TBlock)>, Option<TBlock>),
    While(TExpr, TBlock),
    For {
        var: usize,
        start: TExpr,
        end: TExpr,
        body: TBlock,
    },
    ParFor(Box<TParFor>),
    ForEach(Box<TForEach>),
    Match(Box<TMatch>),
    Break,
    Continue,
    Return(Option<TExpr>),
}

pub struct TParFor {
    pub var: usize,
    pub row: usize,
    /// L'array diviso in parti da `by` elementi.
    pub array: usize,
    pub start: TExpr,
    pub end: TExpr,
    pub by: TExpr,
    pub body: TBlock,
    /// Variabili esterne usate nel corpo, anche dai `par for` al suo interno.
    pub captures: Vec<usize>,
    /// Il nome dell'array diviso, per T06 e per le diagnostiche.
    pub span: Span,
}

pub struct TForEach {
    /// La variabile con la posizione, in `for i, x in a`.
    pub index: Option<usize>,
    /// La copia di ogni elemento, in prestito.
    pub var: usize,
    /// L'array o il testo percorso: una variabile del programma, o una nascosta.
    pub source: usize,
    /// Il valore della variabile nascosta.
    pub init: Option<TExpr>,
    /// Vero se il valore di `init` è del ciclo, che lo libera; altrimenti è un
    /// posto preso in prestito.
    pub owns: bool,
    pub body: TBlock,
    pub pos: u32,
}

pub struct TMatch {
    /// Gli indici della destinazione (`a[i] = match`), calcolati in variabili
    /// nascoste prima del valore esaminato.
    pub hoisted: Vec<(usize, TExpr)>,
    /// Variabile nascosta con le parole del valore esaminato.
    pub var: usize,
    pub value: TExpr,
    /// Vero se `var` possiede il suo valore e va liberata dopo il `match`;
    /// altrimenti è un posto altrui, che i rami prendono in prestito.
    pub owns: bool,
    /// In `let x = match`: la variabile che i rami assegnano.
    pub result: Option<usize>,
    /// Coprono ogni valore: senza `else`, l'ultimo vale per ciò che resta.
    pub arms: Vec<TArm>,
}

pub struct TArm {
    /// Etichette, interi o `bool`; vuoto per `else`.
    pub keys: Vec<i64>,
    /// I letterali di testo.
    pub texts: Vec<Vec<u8>>,
    pub body: TBlock,
}

pub struct TExpr {
    pub kind: TKind,
    /// `None` solo per le chiamate senza valore di ritorno.
    pub ty: Option<Type>,
    /// Inizio nel sorgente: la posizione dei trap.
    pub pos: u32,
    pub end: u32,
}

impl TExpr {
    pub fn span(&self) -> Span {
        Span {
            start: self.pos,
            end: self.end,
        }
    }
}

pub enum TKind {
    Int(i64),
    Float(f64),
    Bool(bool),
    Str(Vec<u8>),
    Var(usize),
    /// Cede una variabile locale: chi riceve il valore ne diventa il proprietario
    /// e la variabile resta vuota.
    Move(usize),
    /// La lettura, sempre in prestito, di un posto.
    Place(Box<Place>),
    /// Un posto passato con `mut`.
    Mut(Box<Place>),
    Call(usize, Vec<TExpr>),
    /// Costruttore: i campi nell'ordine dichiarato.
    Build(Vec<TExpr>),
    /// Un valore di un `enum`: il caso e i suoi campi.
    Variant(usize, Vec<TExpr>),
    /// `e else v`: il valore di `e` se c'è, altrimenti `v`.
    Else(Box<TExpr>, Box<TExpr>),
    /// `x == none`.
    IsNone(Box<TExpr>),
    /// `try e`: se il valore manca, la funzione esce.
    Try(Box<TExpr>),
    /// Un campo di un caso, letto dai posti di `var`. Con `take` il valore passa
    /// a chi lo riceve e i posti restano vuoti.
    Payload {
        var: usize,
        slots: Vec<usize>,
        take: bool,
    },
    Builtin(Builtin, Vec<TExpr>),
    /// La chiamata `externs[k]`, con i parametri della funzione che la avvolge.
    Extern(usize),
    /// `[a, b, c]` o `[]`: un array nuovo.
    Array(Vec<TExpr>),
    Neg(Box<TExpr>),
    Not(Box<TExpr>),
    Chain(Box<TExpr>, Vec<(BinOp, u32, TExpr)>),
}

/// Una radice seguita da campi e indici.
pub struct Place {
    pub root: Root,
    pub steps: Vec<Step>,
    /// Il nome della radice: posizione dei trap dell'indice e delle diagnostiche.
    pub pos: u32,
    pub end: u32,
}

impl Place {
    pub fn span(&self) -> Span {
        Span {
            start: self.pos,
            end: self.end,
        }
    }

    /// La variabile radice, se non è un temporaneo.
    pub fn var(&self) -> Option<usize> {
        match self.root {
            Root::Var(v) => Some(v),
            Root::Temp(_) => None,
        }
    }

    pub fn has_index(&self) -> bool {
        self.steps
            .iter()
            .any(|s| matches!(s.kind, StepKind::Index(_)))
    }

    /// `(a, i)` se il posto è `a[i]` con `a` una variabile.
    pub fn simple_element(&self) -> Option<(usize, &TExpr)> {
        match (&self.root, self.steps.as_slice()) {
            (
                Root::Var(a),
                [Step {
                    kind: StepKind::Index(i),
                    ..
                }],
            ) => Some((*a, i)),
            _ => None,
        }
    }

    /// `(s, i)` se il posto è `s[i]` con `s` una variabile di tipo `str`.
    pub fn simple_byte(&self) -> Option<(usize, &TExpr)> {
        match (&self.root, self.steps.as_slice()) {
            (
                Root::Var(s),
                [Step {
                    kind: StepKind::Byte(i),
                    ..
                }],
            ) => Some((*s, i)),
            _ => None,
        }
    }

    /// Il temporaneo della radice e gli indici, nell'ordine in cui si calcolano.
    pub fn each_child<'a>(&'a self, f: &mut dyn FnMut(&'a TExpr)) {
        if let Root::Temp(e) = &self.root {
            f(e);
        }
        for s in &self.steps {
            if let StepKind::Index(i) | StepKind::Byte(i) = &s.kind {
                f(i);
            }
        }
    }
}

pub enum Root {
    Var(usize),
    /// Un valore senza nome, che vive fino alla fine dell'istruzione.
    Temp(Box<TExpr>),
}

pub struct Step {
    pub kind: StepKind,
    /// Il tipo di ciò che si raggiunge con questo passo.
    pub ty: Type,
}

pub enum StepKind {
    Index(Box<TExpr>),
    /// Il campo che inizia a questo posto della lista piatta.
    Field(usize),
    /// Un byte di una `str`: solo in lettura, sempre l'ultimo passo.
    Byte(Box<TExpr>),
}

#[derive(Clone, Copy, PartialEq)]
pub enum Builtin {
    Print,
    Array,
    Len,
    Copy,
    ToF64,
    ToI64,
    Push,
    Pop,
    Slice,
    ToStr,
    ParseI64,
    ParseF64,
    ReadInput,
    Split,
    Sort,
    Swap,
    IndexOf,
    Fields,
    Trim,
    StartsWith,
    EndsWith,
    Chr,
    Join,
    /// `all_in(x, "set")`: dopo `x`, l'insieme come 4 parole di bit.
    AllIn,
    /// `panic(testo)`: non ritorna.
    Panic,
    /// `fail` in `main`: scrive l'errore ed esce.
    Uncaught,
    Sqrt,
    Abs,
    Min,
    Max,
    BitAnd,
    BitOr,
    BitXor,
    BitNot,
    Shl,
    /// Spostamento a destra logico.
    Shr,
    WrappingAdd,
    WrappingMul,
}

/// Come un'istruzione usa una variabile.
#[derive(Clone, Copy, PartialEq)]
pub enum Access {
    Read,
    /// È la destinazione di un'assegnazione.
    Write,
    /// È passata con `mut`, o divisa da un `par for`.
    Mut,
    /// È ceduta.
    Move,
}

impl TExpr {
    /// Dentro c'è un `try`: calcolarla può uscire dalla funzione.
    pub fn may_exit(&self) -> bool {
        let mut found = matches!(self.kind, TKind::Try(_));
        self.each_child(&mut |c| found = found || c.may_exit());
        found
    }

    pub fn each_child<'a>(&'a self, f: &mut dyn FnMut(&'a TExpr)) {
        match &self.kind {
            TKind::Int(_)
            | TKind::Float(_)
            | TKind::Bool(_)
            | TKind::Str(_)
            | TKind::Var(_)
            | TKind::Move(_)
            | TKind::Extern(_)
            | TKind::Payload { .. } => {}
            TKind::Place(p) | TKind::Mut(p) => p.each_child(f),
            TKind::Call(_, v)
            | TKind::Build(v)
            | TKind::Variant(_, v)
            | TKind::Builtin(_, v)
            | TKind::Array(v) => v.iter().for_each(f),
            TKind::Neg(x) | TKind::Not(x) | TKind::IsNone(x) | TKind::Try(x) => f(x),
            TKind::Else(x, other) => {
                f(x);
                f(other);
            }
            TKind::Chain(first, rest) => {
                f(first);
                rest.iter().for_each(|r| f(&r.2));
            }
        }
    }

    /// L'uso di una variabile fatto da questo nodo, senza i figli.
    pub fn own_access(&self) -> Option<(usize, Access, Span)> {
        match &self.kind {
            TKind::Var(v) => Some((*v, Access::Read, self.span())),
            TKind::Move(v) => Some((*v, Access::Move, self.span())),
            TKind::Place(p) => p.var().map(|v| (v, Access::Read, p.span())),
            TKind::Mut(p) => p.var().map(|v| (v, Access::Mut, p.span())),
            // `var` è nascosta: anche svuotarla non è una cessione del programma.
            TKind::Payload { var, .. } => Some((*var, Access::Read, self.span())),
            _ => None,
        }
    }

    /// Ogni uso di una variabile nell'espressione.
    pub fn accesses(&self, f: &mut dyn FnMut(usize, Access, Span)) {
        if let Some((v, access, span)) = self.own_access() {
            f(v, access, span);
        }
        self.each_child(&mut |c| c.accesses(f));
    }
}

impl TStmt {
    /// Le espressioni proprie dell'istruzione: di `if`, `while` e `for` la sola
    /// intestazione.
    pub fn each_expr<'a>(&'a self, f: &mut dyn FnMut(&'a TExpr)) {
        match self {
            TStmt::Let(_, e) | TStmt::Borrow(_, e) | TStmt::Call(e) => f(e),
            TStmt::Assign { value, .. } => f(value),
            TStmt::Store {
                place,
                value,
                hoisted,
            } => {
                hoisted.iter().for_each(|h| f(&h.1));
                place.each_child(f);
                f(value);
            }
            TStmt::If(arms, _) => arms.iter().for_each(|a| f(&a.0)),
            TStmt::While(c, _) => f(c),
            TStmt::For { start, end, .. } => {
                f(start);
                f(end);
            }
            TStmt::ParFor(p) => {
                f(&p.start);
                f(&p.end);
                f(&p.by);
            }
            TStmt::ForEach(e) => e.init.iter().for_each(f),
            TStmt::Match(m) => {
                m.hoisted.iter().for_each(|h| f(&h.1));
                f(&m.value);
            }
            TStmt::Return(v) => v.iter().for_each(f),
            TStmt::Break | TStmt::Continue => {}
        }
    }

    pub fn each_block<'a>(&'a self, f: &mut dyn FnMut(&'a [TStmt])) {
        match self {
            TStmt::If(arms, els) => {
                arms.iter().for_each(|a| f(&a.1));
                els.iter().for_each(|b| f(b));
            }
            TStmt::While(_, b) | TStmt::For { body: b, .. } => f(b),
            TStmt::ParFor(p) => f(&p.body),
            TStmt::ForEach(e) => f(&e.body),
            TStmt::Match(m) => m.arms.iter().for_each(|a| f(&a.body)),
            _ => {}
        }
    }

    /// Gli usi di variabili dell'istruzione stessa, senza i blocchi annidati.
    pub fn accesses(&self, f: &mut dyn FnMut(usize, Access, Span)) {
        self.own_accesses(f);
        self.each_expr(&mut |e| e.accesses(f));
    }

    /// Gli usi che non stanno in un'espressione: destinazioni e radici percorse
    /// o divise.
    pub fn own_accesses(&self, f: &mut dyn FnMut(usize, Access, Span)) {
        match self {
            TStmt::Assign { var, span, .. } => f(*var, Access::Write, *span),
            TStmt::Store { place, hoisted, .. } => {
                // Anche le variabili nascoste in cui si calcolano gli indici.
                for (v, _) in hoisted {
                    f(*v, Access::Write, place.span());
                }
                if let Some(v) = place.var() {
                    f(v, Access::Write, place.span());
                }
            }
            TStmt::ParFor(p) => f(p.array, Access::Mut, p.span),
            // La variabile nascosta, quella di `let x = match` e gli indici salvati.
            TStmt::Match(m) => {
                let span = m.value.span();
                m.hoisted
                    .iter()
                    .for_each(|h| f(h.0, Access::Write, h.1.span()));
                f(m.var, Access::Write, span);
                if let Some(result) = m.result {
                    f(result, Access::Write, span);
                }
            }
            TStmt::ForEach(e) if e.init.is_none() => {
                let span = Span {
                    start: e.pos,
                    end: e.pos,
                };
                f(e.source, Access::Read, span);
            }
            _ => {}
        }
    }
}
