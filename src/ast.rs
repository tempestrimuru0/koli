//! Albero sintattico. Le catene di operatori dello stesso livello e gli `else if`
//! sono liste piatte: la profondità dell'albero è limitata dal parser.

use crate::diag::Span;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Scalar {
    I64,
    F64,
    Bool,
}

/// Tipo senza parentesi quadre: uno scalare, `str` o il nome di una struct.
#[derive(Clone, Debug)]
pub enum ValueName {
    Scalar(Scalar),
    Str,
    Struct(Ident),
}

#[derive(Clone, Debug)]
pub enum TypeName {
    Value(ValueName),
    Array(Box<TypeName>),
    /// `T?`
    Optional(Box<TypeName>),
    /// `T!`, o `-> !` senza valore.
    Result(Option<Box<TypeName>>),
}

#[derive(Clone, Debug)]
pub struct Ident {
    pub name: String,
    pub span: Span,
}

pub struct Program {
    pub structs: Vec<Struct>,
    pub funcs: Vec<Func>,
}

pub struct Struct {
    pub name: Ident,
    pub fields: Vec<(Ident, TypeName)>,
    /// Solo per un `enum`, che non ha `fields`.
    pub cases: Option<Vec<Case>>,
}

pub struct Case {
    pub name: Ident,
    pub fields: Vec<(Ident, TypeName)>,
}

pub struct Func {
    pub name: Ident,
    pub params: Vec<Param>,
    pub ret: Option<TypeName>,
    pub body: Block,
    /// I nomi delle funzioni che il corpo chiama: per togliere quelle dei moduli
    /// che nessuno raggiunge.
    pub calls: Vec<String>,
    /// Di una funzione `extern`, che non ha corpo: la libreria.
    pub external: Option<External>,
}

pub struct External {
    pub library: String,
    /// Il nome della libreria nel sorgente.
    pub span: Span,
}

pub struct Param {
    pub name: Ident,
    pub ty: TypeName,
    pub mutable: bool,
    /// `nome: own T`: la funzione tiene il valore, e chi chiama lo cede.
    pub own: bool,
}

pub type Block = Vec<Stmt>;

pub struct Stmt {
    pub kind: StmtKind,
    pub span: Span,
}

pub enum StmtKind {
    Let {
        mutable: bool,
        name: Ident,
        /// `var a: [T] = []`.
        ty: Option<TypeName>,
        value: Expr,
    },
    /// `posto = value`; con `op` è `+=` e simili. `target` è un nome seguito
    /// da campi e indici.
    Assign {
        target: Expr,
        op: Option<(BinOp, Span)>,
        value: Expr,
    },
    Call(Expr),
    If {
        arms: Vec<(Expr, Block)>,
        els: Option<Block>,
    },
    While {
        cond: Expr,
        body: Block,
    },
    For {
        name: Ident,
        start: Expr,
        end: Expr,
        body: Block,
    },
    /// `for name in source` e `for index, name in source`
    ForEach {
        index: Option<Ident>,
        name: Ident,
        source: Expr,
        body: Block,
    },
    /// `par for name in start..end, row in mut array by by`
    ParFor {
        name: Ident,
        start: Expr,
        end: Expr,
        row: Ident,
        array: Ident,
        by: Expr,
        body: Block,
    },
    Break,
    Continue,
    Return(Option<Expr>),
    Match(Box<Match>),
    /// `fail testo`.
    Fail(Expr),
    /// `if let x = e { } else { }` e `if var`.
    IfLet {
        mutable: bool,
        name: Ident,
        value: Expr,
        then: Block,
        /// `else err { }`.
        err: Option<Ident>,
        els: Option<Block>,
        keyword: Span,
    },
    WhileLet {
        mutable: bool,
        name: Ident,
        value: Expr,
        body: Block,
        keyword: Span,
    },
    /// `let x = e else { }` e `let x = e else return`: il ramo esce.
    LetElse {
        mutable: bool,
        name: Ident,
        ty: Option<TypeName>,
        value: Expr,
        err: Option<Ident>,
        body: Block,
        keyword: Span,
    },
    /// `f() else err { }`.
    CallElse {
        call: Expr,
        err: Option<Ident>,
        body: Block,
    },
}

pub struct Match {
    pub value: Expr,
    pub arms: Vec<Arm>,
    /// La parola `match`.
    pub keyword: Span,
}

pub struct Arm {
    pub pattern: Pattern,
    pub body: ArmBody,
    pub span: Span,
}

pub enum Pattern {
    /// `caso(a, b)`, oppure più casi senza campi: `a, b`. `bindings` è `None`
    /// senza parentesi.
    Cases {
        names: Vec<Ident>,
        bindings: Option<Vec<Ident>>,
    },
    /// `1, 2`, `'a'`, `"add"`, `true`.
    Literals(Vec<Expr>),
    Else,
}

pub enum ArmBody {
    Block(Block),
    /// `return`, `break`, `continue` o un'assegnazione.
    Stmt(Box<Stmt>),
    /// Una chiamata, o il valore di un `match` usato come valore.
    Expr(Expr),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum BinOp {
    Or,
    And,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    Add,
    Sub,
    Mul,
    Div,
    Rem,
}

pub struct Expr {
    pub kind: ExprKind,
    pub span: Span,
}

pub enum ExprKind {
    Int(i64),
    Float(f64),
    Bool(bool),
    Str(Vec<u8>),
    Var(Ident),
    Index(Box<Expr>, Box<Expr>),
    Call(Ident, Vec<Arg>),
    Field(Box<Expr>, Ident),
    /// Costruttore `Nome(campo: valore, ...)`.
    Build(Ident, Vec<(Ident, Expr)>),
    Paren(Box<Expr>),
    /// `[a, b, c]` o `[]`.
    Array(Vec<Expr>),
    Neg(Box<Expr>),
    Not(Box<Expr>),
    /// `a op b op c`, associativa a sinistra. Lo span è quello dell'operatore.
    Chain(Box<Expr>, Vec<(BinOp, Span, Expr)>),
    /// `Nome.caso(a, b)`: tipo, caso e valori.
    Variant(Ident, Ident, Vec<Expr>),
    /// Ammesso solo a destra di `let`, `var`, `=` e `return`.
    Match(Box<Match>),
    /// `e else v`.
    Else(Box<Expr>, Box<Expr>),
    /// `try e`.
    Try(Box<Expr>),
    /// `e else return` e simili, a destra di `=` e `return`.
    ElseExit(Box<Expr>, Block, Span),
}

pub enum Arg {
    /// `mut posto`.
    Mut(Expr),
    Expr(Expr),
}

impl Arg {
    pub fn span(&self) -> Span {
        match self {
            Arg::Mut(e) | Arg::Expr(e) => e.span,
        }
    }
}
