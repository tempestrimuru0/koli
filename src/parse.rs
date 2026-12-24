//! Parser a discesa ricorsiva.

use std::collections::HashSet;

use crate::ast::*;
use crate::check::is_builtin;
use crate::diag::{Diag, Span};
use crate::lex::{Tok, Token};

const MAX_DEPTH: u32 = 256;

/// Un file usato con `use`: i suoi nomi di primo livello diventano `modulo.nome`.
pub struct Module {
    pub name: String,
    pub names: HashSet<String>,
    /// È il file principale, usato da un altro: `main` resta `main`.
    pub root: bool,
}

impl Module {
    fn prefix(&self, id: &mut Ident) {
        if !(self.root && id.name == "main") {
            id.name = format!("{}.{}", self.name, id.name);
        }
    }
}

/// Aggiunge a `program` le dichiarazioni di un file; `module` manca per il principale.
pub fn parse(
    src: &str,
    tokens: &[Token],
    module: Option<&Module>,
    program: &mut Program,
) -> Result<(), Diag> {
    let mut p = Parser {
        src,
        tokens,
        pos: 0,
        depth: 0,
        module,
        calls: Vec::new(),
    };
    p.uses()?;
    loop {
        p.skip_newlines();
        match p.peek() {
            Tok::Eof => return Ok(()),
            Tok::Struct => program.structs.push(p.struct_decl()?),
            Tok::Enum => program.structs.push(p.enum_decl()?),
            Tok::Ident(n) if n == "extern" && matches!(p.peek_at(1), Tok::Str(_)) => {
                p.external(&mut program.funcs)?
            }
            Tok::Ident(n) if n == "use" => {
                return Err(p
                    .unexpected("a declaration")
                    .help("`use` goes before every other declaration"))
            }
            _ => program.funcs.push(p.func()?),
        }
    }
}

struct Parser<'a> {
    src: &'a str,
    tokens: &'a [Token],
    pos: usize,
    depth: u32,
    module: Option<&'a Module>,
    /// Le funzioni chiamate da quella in corso.
    calls: Vec<String>,
}

type PResult<T> = Result<T, Diag>;

impl Parser<'_> {
    /// `use nome` e `use "file.koli"`, in testa: li ha già letti `load`.
    fn uses(&mut self) -> PResult<()> {
        loop {
            self.skip_newlines();
            let used = matches!(self.peek(), Tok::Ident(n) if n == "use")
                && matches!(self.peek_at(1), Tok::Ident(_) | Tok::Str(_));
            if !used {
                return Ok(());
            }
            self.bump();
            self.bump();
            if !matches!(self.peek(), Tok::Newline | Tok::Eof) {
                return Err(self.unexpected("end of line"));
            }
        }
    }

    /// Un nome di variabile o di parametro: in un modulo ha il prefisso solo se
    /// è anche un nome di primo livello.
    fn local(&mut self) -> PResult<Ident> {
        let mut id = self.ident()?;
        if let Some(m) = self.module.filter(|m| m.names.contains(&id.name)) {
            m.prefix(&mut id);
        }
        Ok(id)
    }

    /// Il nome di un tipo, di una funzione chiamata o di un costruttore: in un
    /// modulo è sempre suo, a meno che non sia di libreria o di un altro modulo.
    fn global(&mut self) -> PResult<Ident> {
        let mut id = self.ident()?;
        if let Some(m) = self.module {
            if !id.name.contains('.') && !is_builtin(&id.name) {
                m.prefix(&mut id);
            }
        }
        Ok(id)
    }

    /// Il nome che una dichiarazione introduce. Il prefisso non deve nascondere
    /// che è già in uso.
    fn declared(&mut self) -> PResult<Ident> {
        if self.module.is_some() {
            if let Tok::Ident(n) = self.peek() {
                if is_builtin(n) || n == "none" {
                    let msg = format!("the name `{n}` is already in use");
                    return Err(Diag::new("E0302", self.span(), msg));
                }
            }
        }
        self.global()
    }

    fn peek(&self) -> &Tok {
        &self.tokens[self.pos].kind
    }

    fn peek_at(&self, n: usize) -> &Tok {
        &self.tokens[(self.pos + n).min(self.tokens.len() - 1)].kind
    }

    fn span(&self) -> Span {
        self.tokens[self.pos].span
    }

    fn prev_end(&self) -> u32 {
        self.tokens[self.pos.saturating_sub(1)].span.end
    }

    fn since(&self, start: Span) -> Span {
        Span {
            start: start.start,
            end: self.prev_end(),
        }
    }

    fn bump(&mut self) -> Span {
        let s = self.span();
        if self.pos + 1 < self.tokens.len() {
            self.pos += 1;
        }
        s
    }

    fn eat(&mut self, t: Tok) -> bool {
        let yes = *self.peek() == t;
        if yes {
            self.bump();
        }
        yes
    }

    fn found(&self) -> String {
        let s = self.span();
        match self.peek() {
            Tok::Newline => "end of line".into(),
            Tok::Eof => "end of file".into(),
            _ => format!("`{}`", &self.src[s.start as usize..s.end as usize]),
        }
    }

    fn unexpected(&self, what: &str) -> Diag {
        Diag::new(
            "E0201",
            self.span(),
            format!("expected {what}, found {}", self.found()),
        )
    }

    fn expect(&mut self, t: Tok, what: &str) -> PResult<Span> {
        if *self.peek() == t {
            Ok(self.bump())
        } else {
            Err(self.unexpected(what))
        }
    }

    fn skip_newlines(&mut self) {
        while *self.peek() == Tok::Newline {
            self.bump();
        }
    }

    fn enter(&mut self) -> PResult<()> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return Err(Diag::new(
                "E0202",
                self.span(),
                format!("nesting deeper than the limit of {MAX_DEPTH}"),
            )
            .help("split the expression with `let` or move the blocks to a function"));
        }
        Ok(())
    }

    fn ident(&mut self) -> PResult<Ident> {
        match self.peek().clone() {
            Tok::Ident(name) => Ok(Ident {
                name,
                span: self.bump(),
            }),
            _ => Err(self.unexpected("a name")),
        }
    }

    fn scalar(&mut self) -> PResult<Scalar> {
        let s = match self.peek() {
            Tok::I64 => Scalar::I64,
            Tok::F64 => Scalar::F64,
            Tok::Bool => Scalar::Bool,
            _ => return Err(self.unexpected("a type `i64`, `f64` or `bool`")),
        };
        self.bump();
        Ok(s)
    }

    fn value_type(&mut self) -> PResult<ValueName> {
        match self.peek() {
            Tok::Ident(_) => Ok(ValueName::Struct(self.global()?)),
            Tok::I64 | Tok::F64 | Tok::Bool => Ok(ValueName::Scalar(self.scalar()?)),
            Tok::TyStr => {
                self.bump();
                Ok(ValueName::Str)
            }
            _ => {
                Err(self.unexpected("a type: `i64`, `f64`, `bool`, `str` or the name of a struct"))
            }
        }
    }

    fn ty(&mut self) -> PResult<TypeName> {
        let base = if *self.peek() != Tok::LBracket {
            TypeName::Value(self.value_type()?)
        } else {
            self.enter()?;
            self.bump();
            let elem = self.ty()?;
            self.expect(Tok::RBracket, "`]`")?;
            self.depth -= 1;
            TypeName::Array(Box::new(elem))
        };
        let ty = match self.peek() {
            Tok::Question => TypeName::Optional(Box::new(base)),
            Tok::Bang => TypeName::Result(Some(Box::new(base))),
            _ => return Ok(base),
        };
        self.bump();
        if matches!(self.peek(), Tok::Question | Tok::Bang) {
            return Err(
                Diag::new("E0703", self.span(), "`?` and `!` cannot be combined")
                    .help("for an error with more data use an `enum`"),
            );
        }
        Ok(ty)
    }

    /// Dentro le graffe di una struct gli a capo non contano.
    fn struct_decl(&mut self) -> PResult<Struct> {
        self.expect(Tok::Struct, "`struct`")?;
        let name = self.declared()?;
        self.expect(Tok::LBrace, "`{`")?;
        let mut fields = Vec::new();
        loop {
            self.skip_newlines();
            let field = self.ident()?;
            self.skip_newlines();
            self.expect(Tok::Colon, "`:`")?;
            self.skip_newlines();
            fields.push((field, self.ty()?));
            self.skip_newlines();
            let comma = self.eat(Tok::Comma);
            self.skip_newlines();
            if self.eat(Tok::RBrace) {
                return Ok(Struct {
                    name,
                    fields,
                    cases: None,
                });
            }
            if !comma {
                return Err(self.unexpected("`,` o `}`"));
            }
        }
    }

    /// `enum Nome { caso(campo: tipo, ...), caso }`: gli a capo non contano.
    fn enum_decl(&mut self) -> PResult<Struct> {
        self.expect(Tok::Enum, "`enum`")?;
        let name = self.declared()?;
        self.expect(Tok::LBrace, "`{`")?;
        let mut cases = Vec::new();
        loop {
            self.skip_newlines();
            let case = self.ident()?;
            let mut fields = Vec::new();
            if self.eat(Tok::LParen) {
                loop {
                    let field = self.ident()?;
                    self.expect(Tok::Colon, "`:`")?;
                    fields.push((field, self.ty()?));
                    if self.list_end(Tok::RParen, "`,` o `)`")? {
                        break;
                    }
                }
            }
            cases.push(Case { name: case, fields });
            self.skip_newlines();
            let comma = self.eat(Tok::Comma);
            self.skip_newlines();
            if self.eat(Tok::RBrace) {
                return Ok(Struct {
                    name,
                    fields: Vec::new(),
                    cases: Some(cases),
                });
            }
            if !comma {
                return Err(self.unexpected("`,` o `}`"));
            }
        }
    }

    /// `match e { modello => ramo }`, un ramo per riga.
    fn match_expr(&mut self) -> PResult<Match> {
        self.enter()?;
        let keyword = self.expect(Tok::Match, "`match`")?;
        let value = self.expr()?;
        self.expect(Tok::LBrace, "`{`")?;
        let mut arms = Vec::new();
        loop {
            self.skip_newlines();
            if self.eat(Tok::RBrace) {
                break;
            }
            let start = self.span();
            let pattern = self.pattern()?;
            self.expect(Tok::FatArrow, "`=>`")?;
            let body = self.arm_body()?;
            arms.push(Arm {
                pattern,
                body,
                span: self.since(start),
            });
            match self.peek() {
                Tok::Newline | Tok::RBrace => {}
                _ => {
                    return Err(Diag::new(
                        "E0205",
                        self.span(),
                        format!("expected end of line, found {}", self.found()),
                    )
                    .help("write one arm per line"))
                }
            }
        }
        self.depth -= 1;
        Ok(Match {
            value,
            arms,
            keyword,
        })
    }

    fn pattern(&mut self) -> PResult<Pattern> {
        match self.peek() {
            Tok::Else => {
                self.bump();
                Ok(Pattern::Else)
            }
            Tok::Ident(_) => {
                let mut names = vec![self.ident()?];
                let mut bindings = None;
                if self.eat(Tok::LParen) {
                    let mut list = Vec::new();
                    loop {
                        list.push(self.local()?);
                        if self.eat(Tok::RParen) {
                            break;
                        }
                        self.expect(Tok::Comma, "`,` o `)`")?;
                    }
                    bindings = Some(list);
                } else {
                    while self.eat(Tok::Comma) {
                        names.push(self.ident()?);
                    }
                }
                Ok(Pattern::Cases { names, bindings })
            }
            Tok::Int(_) | Tok::Minus | Tok::Str(_) | Tok::True | Tok::False => {
                let mut literals = vec![self.unary()?];
                while self.eat(Tok::Comma) {
                    literals.push(self.unary()?);
                }
                Ok(Pattern::Literals(literals))
            }
            _ => Err(self.unexpected("a case, a literal or `else`")),
        }
    }

    fn arm_body(&mut self) -> PResult<ArmBody> {
        match self.peek() {
            Tok::LBrace => Ok(ArmBody::Block(self.block()?)),
            Tok::Return | Tok::Break | Tok::Continue | Tok::Fail => {
                Ok(ArmBody::Stmt(Box::new(self.stmt()?)))
            }
            // `panic` è un'uscita, anche dove il ramo deve dare un valore.
            Tok::Ident(n) if n == "panic" => Ok(ArmBody::Stmt(Box::new(self.stmt()?))),
            Tok::Ident(_) => {
                // Un nome seguito da `=` è un'assegnazione, altrimenti un valore.
                let start = self.span();
                let from = self.pos;
                let value = self.expr()?;
                if !matches!(
                    self.peek(),
                    Tok::Assign
                        | Tok::PlusEq
                        | Tok::MinusEq
                        | Tok::StarEq
                        | Tok::SlashEq
                        | Tok::PercentEq
                ) {
                    return Ok(ArmBody::Expr(value));
                }
                // Da capo, come istruzione: la destinazione è un posto.
                self.pos = from;
                let stmt = self.stmt()?;
                debug_assert!(stmt.span.start == start.start);
                Ok(ArmBody::Stmt(Box::new(stmt)))
            }
            _ => Ok(ArmBody::Expr(self.expr()?)),
        }
    }

    /// A destra di `let`, `var`, `=` e `return` può stare un `match`.
    fn value_or_match(&mut self) -> PResult<Expr> {
        if *self.peek() != Tok::Match {
            return self.expr();
        }
        let start = self.span();
        let m = self.match_expr()?;
        Ok(Expr {
            kind: ExprKind::Match(Box::new(m)),
            span: self.since(start),
        })
    }

    /// `extern "libreria" { fn ... }`: solo le intestazioni, una per riga.
    fn external(&mut self, funcs: &mut Vec<Func>) -> PResult<()> {
        self.bump();
        let span = self.span();
        let Tok::Str(library) = self.peek().clone() else {
            return Err(self.unexpected("the name of a library"));
        };
        let library = String::from_utf8_lossy(&library).into_owned();
        self.bump();
        self.expect(Tok::LBrace, "`{`")?;
        loop {
            self.skip_newlines();
            if self.eat(Tok::RBrace) {
                return Ok(());
            }
            let mut f = self.header()?;
            f.external = Some(External {
                library: library.clone(),
                span,
            });
            funcs.push(f);
            if !matches!(self.peek(), Tok::Newline | Tok::RBrace) {
                return Err(self.unexpected("end of line: an `extern` function has no body"));
            }
        }
    }

    fn func(&mut self) -> PResult<Func> {
        let mut f = self.header()?;
        f.body = self.block()?;
        f.calls = std::mem::take(&mut self.calls);
        Ok(f)
    }

    /// `fn nome(parametri) -> tipo`, senza il corpo.
    fn header(&mut self) -> PResult<Func> {
        self.expect(Tok::Fn, "`fn`")?;
        let name = self.declared()?;
        self.calls.clear();
        self.expect(Tok::LParen, "`(`")?;
        let mut params = Vec::new();
        if !self.eat(Tok::RParen) {
            loop {
                let name = self.local()?;
                self.expect(Tok::Colon, "`:`")?;
                let mutable = self.eat(Tok::Mut);
                // `own` non è una parola riservata: lo è solo davanti a un tipo.
                let own = !mutable
                    && matches!(self.peek(), Tok::Ident(n) if n == "own")
                    && matches!(
                        self.peek_at(1),
                        Tok::Ident(_)
                            | Tok::I64
                            | Tok::F64
                            | Tok::Bool
                            | Tok::TyStr
                            | Tok::LBracket
                    );
                if own {
                    self.bump();
                }
                let ty = self.ty()?;
                params.push(Param {
                    name,
                    ty,
                    mutable,
                    own,
                });
                if self.list_end(Tok::RParen, "`,` o `)`")? {
                    break;
                }
            }
        }
        let ret = if !self.eat(Tok::Arrow) {
            None
        } else if self.eat(Tok::Bang) {
            // `-> !`: nessun valore, ma può fallire.
            Some(TypeName::Result(None))
        } else {
            Some(self.ty()?)
        };
        Ok(Func {
            name,
            params,
            ret,
            body: Vec::new(),
            calls: Vec::new(),
            external: None,
        })
    }

    fn block(&mut self) -> PResult<Block> {
        self.enter()?;
        self.expect(Tok::LBrace, "`{`")?;
        let mut stmts = Vec::new();
        loop {
            self.skip_newlines();
            if self.eat(Tok::RBrace) {
                break;
            }
            stmts.push(self.stmt()?);
            match self.peek() {
                Tok::Newline | Tok::RBrace => {}
                Tok::Eof => return Err(self.unexpected("`}`")),
                _ => {
                    return Err(Diag::new(
                        "E0205",
                        self.span(),
                        format!("expected end of line, found {}", self.found()),
                    )
                    .help("write one statement per line"))
                }
            }
        }
        self.depth -= 1;
        Ok(stmts)
    }

    fn stmt(&mut self) -> PResult<Stmt> {
        let start = self.span();
        let kind = match self.peek() {
            Tok::Let | Tok::Var => {
                let mutable = *self.peek() == Tok::Var;
                self.bump();
                let name = self.local()?;
                let ty = if self.eat(Tok::Colon) {
                    Some(self.ty()?)
                } else {
                    None
                };
                self.expect(Tok::Assign, "`=`")?;
                let value = self.value_or_match()?;
                if *self.peek() != Tok::Else || matches!(value.kind, ExprKind::Match(_)) {
                    StmtKind::Let {
                        mutable,
                        name,
                        ty,
                        value,
                    }
                } else {
                    let keyword = self.bump();
                    if self.starts_exit() || self.starts_else_block() {
                        let (err, body) = self.else_block()?;
                        StmtKind::LetElse {
                            mutable,
                            name,
                            ty,
                            value,
                            err,
                            body,
                            keyword,
                        }
                    } else {
                        let value = self.else_value(value)?;
                        StmtKind::Let {
                            mutable,
                            name,
                            ty,
                            value,
                        }
                    }
                }
            }
            Tok::Ident(_) => match self.peek_at(1) {
                Tok::LParen => {
                    let call = self.call()?;
                    self.check_no_suffix()?;
                    if self.eat(Tok::Else) {
                        let (err, body) = self.else_block()?;
                        StmtKind::CallElse { call, err, body }
                    } else {
                        StmtKind::Call(call)
                    }
                }
                _ => {
                    let target = self.place()?;
                    let op = match self.peek() {
                        Tok::PlusEq => Some(BinOp::Add),
                        Tok::MinusEq => Some(BinOp::Sub),
                        Tok::StarEq => Some(BinOp::Mul),
                        Tok::SlashEq => Some(BinOp::Div),
                        Tok::PercentEq => Some(BinOp::Rem),
                        _ => None,
                    };
                    let op = match op {
                        Some(op) => Some((op, self.bump())),
                        None => {
                            self.expect(Tok::Assign, "`=`, `[`, `.` o `(`")?;
                            None
                        }
                    };
                    let value = if op.is_none() {
                        let value = self.value_or_match()?;
                        self.else_tail(value)?
                    } else {
                        self.expr()?
                    };
                    StmtKind::Assign { target, op, value }
                }
            },
            Tok::If if matches!(self.peek_at(1), Tok::Let | Tok::Var) => self.if_let()?,
            Tok::If => self.if_stmt()?,
            Tok::Match => StmtKind::Match(Box::new(self.match_expr()?)),
            Tok::Fail => {
                self.bump();
                StmtKind::Fail(self.expr()?)
            }
            // `try f()` come istruzione, e `try f() else ...` non ha senso.
            Tok::Try => StmtKind::Call(self.expr()?),
            Tok::While if matches!(self.peek_at(1), Tok::Let | Tok::Var) => {
                let keyword = self.bump();
                let (mutable, name, value) = self.binding_head()?;
                let body = self.block()?;
                StmtKind::WhileLet {
                    mutable,
                    name,
                    value,
                    body,
                    keyword,
                }
            }
            Tok::While => {
                self.bump();
                let cond = self.expr()?;
                let body = self.block()?;
                StmtKind::While { cond, body }
            }
            Tok::For => {
                self.bump();
                let mut name = self.local()?;
                // `for i, x in a`: posizione ed elemento.
                let index = if self.eat(Tok::Comma) {
                    let index = std::mem::replace(&mut name, self.local()?);
                    Some(index)
                } else {
                    None
                };
                self.expect(Tok::In, "`in`")?;
                let start = self.expr()?;
                if index.is_none() && self.eat(Tok::DotDot) {
                    let end = self.expr()?;
                    let body = self.block()?;
                    StmtKind::For {
                        name,
                        start,
                        end,
                        body,
                    }
                } else {
                    let body = self.block()?;
                    StmtKind::ForEach {
                        index,
                        name,
                        source: start,
                        body,
                    }
                }
            }
            Tok::Par => self.par_for()?,
            Tok::Break => {
                self.bump();
                StmtKind::Break
            }
            Tok::Continue => {
                self.bump();
                StmtKind::Continue
            }
            Tok::Return => {
                self.bump();
                if matches!(self.peek(), Tok::Newline | Tok::RBrace | Tok::Eof) {
                    StmtKind::Return(None)
                } else {
                    let value = self.value_or_match()?;
                    StmtKind::Return(Some(self.else_tail(value)?))
                }
            }
            Tok::Else => {
                return Err(self
                    .unexpected("a statement")
                    .help("`else` goes on the same line as the `}`"))
            }
            _ => return Err(self.unexpected("a statement")),
        };
        Ok(Stmt {
            kind,
            span: self.since(start),
        })
    }

    fn par_for(&mut self) -> PResult<StmtKind> {
        self.expect(Tok::Par, "`par`")?;
        self.expect(Tok::For, "`for` after `par`")?;
        let name = self.local()?;
        self.expect(Tok::In, "`in`")?;
        let start = self.expr()?;
        self.expect(Tok::DotDot, "`..`")?;
        let end = self.expr()?;
        self.expect(Tok::Comma, "`, row in mut array by n`")?;
        let row = self.local()?;
        self.expect(Tok::In, "`in`")?;
        self.expect(Tok::Mut, "`mut`")?;
        let array = self.local()?;
        self.expect(Tok::By, "`by`")?;
        let by = self.expr()?;
        let body = self.block()?;
        Ok(StmtKind::ParFor {
            name,
            start,
            end,
            row,
            array,
            by,
            body,
        })
    }

    /// `let x = e` in testa a `if` e `while`.
    fn binding_head(&mut self) -> PResult<(bool, Ident, Expr)> {
        let mutable = *self.peek() == Tok::Var;
        self.bump();
        let name = self.local()?;
        self.expect(Tok::Assign, "`=`")?;
        let value = self.expr()?;
        Ok((mutable, name, value))
    }

    fn if_let(&mut self) -> PResult<StmtKind> {
        let keyword = self.expect(Tok::If, "`if`")?;
        let (mutable, name, value) = self.binding_head()?;
        let then = self.block()?;
        let (mut err, mut els) = (None, None);
        if self.eat(Tok::Else) {
            if *self.peek() == Tok::If {
                els = Some(vec![self.stmt()?]);
            } else {
                err = self.err_name()?;
                els = Some(self.block()?);
            }
        }
        Ok(StmtKind::IfLet {
            mutable,
            name,
            value,
            then,
            err,
            els,
            keyword,
        })
    }

    /// Dopo `else`: `err`, se è seguito da un blocco.
    fn err_name(&mut self) -> PResult<Option<Ident>> {
        if matches!(self.peek(), Tok::Ident(_)) && *self.peek_at(1) == Tok::LBrace {
            return Ok(Some(self.local()?));
        }
        Ok(None)
    }

    fn starts_exit(&self) -> bool {
        matches!(
            self.peek(),
            Tok::Return | Tok::Break | Tok::Continue | Tok::Fail
        ) || matches!(self.peek(), Tok::Ident(n) if n == "panic")
    }

    fn starts_else_block(&self) -> bool {
        *self.peek() == Tok::LBrace
            || (matches!(self.peek(), Tok::Ident(_)) && *self.peek_at(1) == Tok::LBrace)
    }

    /// Il ramo di `else` che esce: un blocco, o una sola istruzione che esce.
    fn else_block(&mut self) -> PResult<(Option<Ident>, Block)> {
        if self.starts_exit() {
            return Ok((None, vec![self.stmt()?]));
        }
        let err = self.err_name()?;
        Ok((err, self.block()?))
    }

    /// Dopo `else` un valore: `e else v`.
    fn else_value(&mut self, e: Expr) -> PResult<Expr> {
        let start = e.span;
        if self.starts_exit() || *self.peek() == Tok::LBrace {
            return Err(self.unexpected("a value after `else`").help(
                "`else` with `return` or with a block goes after `let`: save the value first",
            ));
        }
        let other = self.expr()?;
        Ok(Expr {
            kind: ExprKind::Else(Box::new(e), Box::new(other)),
            span: self.since(start),
        })
    }

    /// A destra di `=` e `return`: `else v`, o `else` con un'uscita.
    fn else_tail(&mut self, e: Expr) -> PResult<Expr> {
        if *self.peek() != Tok::Else || matches!(e.kind, ExprKind::Match(_)) {
            return Ok(e);
        }
        let keyword = self.bump();
        if !self.starts_exit() {
            return self.else_value(e);
        }
        let start = e.span;
        let body = vec![self.stmt()?];
        Ok(Expr {
            kind: ExprKind::ElseExit(Box::new(e), body, keyword),
            span: self.since(start),
        })
    }

    fn if_stmt(&mut self) -> PResult<StmtKind> {
        let mut arms = Vec::new();
        loop {
            self.expect(Tok::If, "`if`")?;
            let cond = self.expr()?;
            let body = self.block()?;
            arms.push((cond, body));
            if !self.eat(Tok::Else) {
                return Ok(StmtKind::If { arms, els: None });
            }
            // `else if let` è un `else` con dentro un `if let`.
            if *self.peek() == Tok::If && matches!(self.peek_at(1), Tok::Let | Tok::Var) {
                let els = Some(vec![self.stmt()?]);
                return Ok(StmtKind::If { arms, els });
            }
            if *self.peek() != Tok::If {
                let els = Some(self.block()?);
                return Ok(StmtKind::If { arms, els });
            }
        }
    }

    /// Espressione completa: livello `or` / `and`, che non si mescolano.
    fn expr(&mut self) -> PResult<Expr> {
        self.enter()?;
        let first = self.not_expr()?;
        let (tok, op) = match self.peek() {
            Tok::And => (Tok::And, BinOp::And),
            Tok::Or => (Tok::Or, BinOp::Or),
            _ => {
                self.depth -= 1;
                return Ok(first);
            }
        };
        let mut rest = Vec::new();
        while *self.peek() == tok {
            let span = self.bump();
            rest.push((op, span, self.not_expr()?));
        }
        if matches!(self.peek(), Tok::And | Tok::Or) {
            return Err(Diag::new(
                "E0203",
                self.span(),
                "`and` and `or` in the same expression need parentheses",
            )
            .help("for example `(a and b) or c`"));
        }
        self.depth -= 1;
        Ok(chain(first, rest))
    }

    fn not_expr(&mut self) -> PResult<Expr> {
        if *self.peek() != Tok::Not {
            return self.cmp();
        }
        self.enter()?;
        let start = self.bump();
        let e = self.not_expr()?;
        self.depth -= 1;
        Ok(Expr {
            kind: ExprKind::Not(Box::new(e)),
            span: self.since(start),
        })
    }

    fn cmp_op(&self) -> Option<BinOp> {
        Some(match self.peek() {
            Tok::EqEq => BinOp::Eq,
            Tok::Ne => BinOp::Ne,
            Tok::Lt => BinOp::Lt,
            Tok::Le => BinOp::Le,
            Tok::Gt => BinOp::Gt,
            Tok::Ge => BinOp::Ge,
            _ => return None,
        })
    }

    fn cmp(&mut self) -> PResult<Expr> {
        let first = self.add()?;
        let Some(op) = self.cmp_op() else {
            return Ok(first);
        };
        let span = self.bump();
        let rhs = self.add()?;
        if self.cmp_op().is_some() {
            return Err(
                Diag::new("E0204", self.span(), "comparisons cannot be chained")
                    .help("write `a < b and b < c`"),
            );
        }
        Ok(chain(first, vec![(op, span, rhs)]))
    }

    fn add(&mut self) -> PResult<Expr> {
        let first = self.mul()?;
        let mut rest = Vec::new();
        loop {
            let op = match self.peek() {
                Tok::Plus => BinOp::Add,
                Tok::Minus => BinOp::Sub,
                _ => return Ok(chain(first, rest)),
            };
            let span = self.bump();
            rest.push((op, span, self.mul()?));
        }
    }

    fn mul(&mut self) -> PResult<Expr> {
        let first = self.unary()?;
        let mut rest = Vec::new();
        loop {
            let op = match self.peek() {
                Tok::Star => BinOp::Mul,
                Tok::Slash => BinOp::Div,
                Tok::Percent => BinOp::Rem,
                _ => return Ok(chain(first, rest)),
            };
            let span = self.bump();
            rest.push((op, span, self.unary()?));
        }
    }

    fn unary(&mut self) -> PResult<Expr> {
        if *self.peek() == Tok::Try {
            self.enter()?;
            let start = self.bump();
            let e = self.unary()?;
            self.depth -= 1;
            return Ok(Expr {
                kind: ExprKind::Try(Box::new(e)),
                span: self.since(start),
            });
        }
        if *self.peek() != Tok::Minus {
            return self.primary();
        }
        let start = self.bump();
        // Il meno si fonde con il letterale che lo segue.
        let lit = match *self.peek() {
            Tok::Int(v) if v <= 1 << 63 => Some(ExprKind::Int(0i64.wrapping_sub_unsigned(v))),
            Tok::Float(v) => Some(ExprKind::Float(-v)),
            _ => None,
        };
        if let Some(kind) = lit {
            self.bump();
            return Ok(Expr {
                kind,
                span: self.since(start),
            });
        }
        self.enter()?;
        let e = self.unary()?;
        self.depth -= 1;
        Ok(Expr {
            kind: ExprKind::Neg(Box::new(e)),
            span: self.since(start),
        })
    }

    fn primary(&mut self) -> PResult<Expr> {
        let start = self.span();
        let kind = match self.peek().clone() {
            Tok::Int(v) => {
                let v = i64::try_from(v).map_err(|_| {
                    Diag::new("E0103", start, "integer literal out of range for i64")
                })?;
                self.bump();
                ExprKind::Int(v)
            }
            Tok::Float(v) => {
                self.bump();
                ExprKind::Float(v)
            }
            Tok::Str(v) => {
                self.bump();
                ExprKind::Str(v)
            }
            Tok::True | Tok::False => {
                let v = *self.peek() == Tok::True;
                self.bump();
                ExprKind::Bool(v)
            }
            Tok::LParen => {
                self.bump();
                let mut e = self.expr()?;
                if self.eat(Tok::Else) {
                    e = self.else_value(e)?;
                }
                self.expect(Tok::RParen, "`)`")?;
                let e = Expr {
                    kind: ExprKind::Paren(Box::new(e)),
                    span: self.since(start),
                };
                return self.suffixes(e);
            }
            // A inizio espressione `[` è un array nuovo, dopo un nome un indice.
            Tok::LBracket => {
                self.bump();
                let mut items = Vec::new();
                if !self.eat(Tok::RBracket) {
                    loop {
                        items.push(self.expr()?);
                        if self.list_end(Tok::RBracket, "`,` o `]`")? {
                            break;
                        }
                    }
                }
                let e = Expr {
                    kind: ExprKind::Array(items),
                    span: self.since(start),
                };
                return self.suffixes(e);
            }
            Tok::Ident(_) if *self.peek_at(1) == Tok::LParen => {
                // `Nome(campo: ...)` è un costruttore, ogni altra forma una chiamata.
                let build =
                    matches!(self.peek_at(2), Tok::Ident(_)) && *self.peek_at(3) == Tok::Colon;
                let e = if build { self.build()? } else { self.call()? };
                return self.suffixes(e);
            }
            // `Nome.caso(...)`: un valore di un `enum`.
            Tok::Ident(_)
                if *self.peek_at(1) == Tok::Dot
                    && matches!(self.peek_at(2), Tok::Ident(_))
                    && *self.peek_at(3) == Tok::LParen =>
            {
                let e = self.variant()?;
                return self.suffixes(e);
            }
            Tok::Ident(_) => return self.place(),
            _ => return Err(self.unexpected("an expression")),
        };
        let e = Expr {
            kind,
            span: self.since(start),
        };
        self.check_no_suffix()?;
        Ok(e)
    }

    /// Un nome seguito da campi e indici.
    fn place(&mut self) -> PResult<Expr> {
        let name = self.local()?;
        let span = name.span;
        self.suffixes(Expr {
            kind: ExprKind::Var(name),
            span,
        })
    }

    /// I `.campo` e `[indice]` che seguono un'espressione. Ognuno è un livello di
    /// annidamento dell'albero, quindi conta per il limite.
    fn suffixes(&mut self, mut e: Expr) -> PResult<Expr> {
        let start = e.span;
        let mut levels = 0;
        loop {
            let kind = match self.peek() {
                Tok::LBracket => {
                    self.enter()?;
                    self.bump();
                    let index = self.expr()?;
                    self.expect(Tok::RBracket, "`]`")?;
                    ExprKind::Index(Box::new(e), Box::new(index))
                }
                Tok::Dot => {
                    self.enter()?;
                    self.bump();
                    ExprKind::Field(Box::new(e), self.ident()?)
                }
                _ => {
                    self.depth -= levels;
                    return Ok(e);
                }
            };
            levels += 1;
            e = Expr {
                kind,
                span: self.since(start),
            };
        }
    }

    /// Dopo una chiamata a istruzione o un letterale non c'è niente da indicizzare.
    fn check_no_suffix(&self) -> PResult<()> {
        if matches!(self.peek(), Tok::LBracket | Tok::Dot) {
            return Err(self
                .unexpected("an operator")
                .help("assign to and index from a name: save the value first with `let`"));
        }
        Ok(())
    }

    /// Dopo un elemento di una lista: vero se la lista è chiusa. Una virgola prima
    /// della chiusura è ammessa.
    fn list_end(&mut self, close: Tok, expected: &str) -> PResult<bool> {
        if self.eat(close.clone()) {
            return Ok(true);
        }
        self.expect(Tok::Comma, expected)?;
        Ok(self.eat(close))
    }

    fn build(&mut self) -> PResult<Expr> {
        let name = self.global()?;
        let start = name.span;
        self.expect(Tok::LParen, "`(`")?;
        let mut fields = Vec::new();
        loop {
            let field = self.ident()?;
            self.expect(Tok::Colon, "`:`")?;
            fields.push((field, self.expr()?));
            if self.list_end(Tok::RParen, "`,` o `)`")? {
                break;
            }
        }
        Ok(Expr {
            kind: ExprKind::Build(name, fields),
            span: self.since(start),
        })
    }

    fn variant(&mut self) -> PResult<Expr> {
        let name = self.global()?;
        let start = name.span;
        self.expect(Tok::Dot, "`.`")?;
        let case = self.ident()?;
        self.expect(Tok::LParen, "`(`")?;
        let mut values = Vec::new();
        if !self.eat(Tok::RParen) {
            loop {
                values.push(self.expr()?);
                if self.list_end(Tok::RParen, "`,` o `)`")? {
                    break;
                }
            }
        }
        Ok(Expr {
            kind: ExprKind::Variant(name, case, values),
            span: self.since(start),
        })
    }

    fn call(&mut self) -> PResult<Expr> {
        let name = self.global()?;
        self.calls.push(name.name.clone());
        let start = name.span;
        self.expect(Tok::LParen, "`(`")?;
        let mut args = Vec::new();
        if !self.eat(Tok::RParen) {
            loop {
                if self.eat(Tok::Mut) {
                    args.push(Arg::Mut(self.place()?));
                } else {
                    let mut e = self.expr()?;
                    if self.eat(Tok::Else) {
                        e = self.else_value(e)?;
                    }
                    args.push(Arg::Expr(e));
                }
                if self.list_end(Tok::RParen, "`,` o `)`")? {
                    break;
                }
            }
        }
        Ok(Expr {
            kind: ExprKind::Call(name, args),
            span: self.since(start),
        })
    }
}

fn chain(first: Expr, rest: Vec<(BinOp, Span, Expr)>) -> Expr {
    let Some(last) = rest.last() else {
        return first;
    };
    let span = Span {
        start: first.span.start,
        end: last.2.span.end,
    };
    Expr {
        kind: ExprKind::Chain(Box::new(first), rest),
        span,
    }
}
