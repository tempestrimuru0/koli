//! `T?` e `T!`: un valore che può mancare.
//!
//! Sono due `enum` che il compilatore dichiara da sé: `T?` ha i casi `none` e
//! `some(value)`, `T!` i casi `err(msg)` e `ok(value)`. L'etichetta 0 vuol dire
//! che il valore manca. Possesso, copia e liberazione sono quelli degli `enum`;
//! `if let`, `while let` e le forme di `else` diventano `match`.

use super::matches::Subject;
use super::*;

/// Quale dei due.
#[derive(Clone, Copy, PartialEq)]
pub enum Wrap {
    Optional,
    Result,
}

/// Ciò che riceve il nome di `if let` e simili.
pub(super) struct Taken<'a> {
    pub mutable: bool,
    pub name: &'a Ident,
    pub value: &'a Expr,
    pub keyword: Span,
}

impl Checker<'_> {
    /// Il tipo `T?` o `T!`; senza `inner`, quello di `-> !`.
    pub(super) fn wrap_type(&mut self, kind: Wrap, inner: Option<Type>) -> Type {
        let found = self
            .structs
            .iter()
            .position(|s| s.wrapper == Some((kind, inner)));
        if let Some(s) = found {
            return Type::Struct(s);
        }
        let mark = match kind {
            Wrap::Optional => "?",
            Wrap::Result => "!",
        };
        let name = inner.map_or_else(|| mark.to_string(), |t| self.type_name(t) + mark);
        let case = |name: &str, field: Option<(&str, Type)>| TCase {
            name: name.to_string(),
            fields: field
                .map(|(n, t)| (n.to_string(), t, Vec::new()))
                .into_iter()
                .collect(),
        };
        let held = inner.map(|t| ("value", t));
        let cases = match kind {
            Wrap::Optional => vec![case("none", None), case("some", held)],
            Wrap::Result => vec![case("err", Some(("msg", Type::Str))), case("ok", held)],
        };
        let s = self.structs.len();
        self.structs.push(TStruct {
            name,
            fields: Vec::new(),
            flat: Vec::new(),
            broken: matches!(inner, Some(Type::Struct(t)) if self.structs[t].broken),
            cases,
            wrapper: Some((kind, inner)),
        });
        // Durante le dichiarazioni la disposizione arriva con le altre.
        if self.laid_out && !self.structs[s].broken {
            self.lay_enum(s);
        }
        Type::Struct(s)
    }

    pub(super) fn wrapper(&self, t: Type) -> Option<(Wrap, Option<Type>)> {
        match t {
            Type::Struct(s) => self.structs[s].wrapper,
            _ => None,
        }
    }

    /// E0706: un `T?` o un `T!` usato come se fosse un `T`.
    pub(super) fn not_unwrapped(&mut self, t: Type, span: Span) -> bool {
        if self.wrapper(t).is_none() {
            return false;
        }
        let text = self.text(span).to_string();
        let name = self.type_name(t);
        self.err_help(
            "E0706",
            span,
            format!("`{text}` è un `{name}`: il valore può mancare"),
            format!("`if let x = {text} {{ ... }}`, oppure `{text} else ...`"),
        );
        true
    }

    /// `none` dove il tipo è noto, o il `T` che diventa `T?` o `T!`.
    pub(super) fn wrapped(&mut self, e: &Expr, want: Type) -> Option<TExpr> {
        let (kind, inner) = self.wrapper(want).expect("un `T?` o un `T!`");
        if is_none(e) && !self.visible.contains_key("none") {
            if kind == Wrap::Result {
                let help = "con un errore si esce con `fail \"messaggio\"`";
                let msg = format!("`{}` non ha `none`", self.type_name(want));
                self.err_help("E0401", e.span, msg, help);
                return None;
            }
            return Some(self.variant_value(0, Vec::new(), want, e.span));
        }
        let v = match inner {
            Some(inner) => self.value(e, Some(inner))?,
            None => self.expr(e)?,
        };
        if v.ty == inner {
            let v = self.own(v)?;
            return Some(self.variant_value(1, vec![v], want, e.span));
        }
        Some(v)
    }

    fn variant_value(&mut self, case: usize, values: Vec<TExpr>, ty: Type, span: Span) -> TExpr {
        TExpr {
            kind: TKind::Variant(case, values),
            ty: Some(ty),
            pos: span.start,
            end: span.end,
        }
    }

    /// Il valore da cui estrarre: di tipo `T?` o `T!`, altrimenti E0401.
    fn optional_value(&mut self, e: &Expr) -> Option<(TExpr, Wrap, Option<Type>)> {
        let v = self.expr(e)?;
        let ty = v.ty?;
        let Some((kind, inner)) = self.wrapper(ty) else {
            let msg = format!("qui serve un `T?` o un `T!`, non `{}`", self.type_name(ty));
            self.err("E0401", e.span, msg);
            return None;
        };
        Some((v, kind, inner))
    }

    /// Come si tiene il valore esaminato: un posto che contiene array si presta,
    /// un nome intero si cede se `cede`, ogni altro valore è del `match`.
    fn hold(&mut self, mut v: TExpr, cede: bool) -> Option<(Subject, TExpr)> {
        let ty = v.ty?;
        let mut root = None;
        if self.is_container(ty) {
            match &v.kind {
                TKind::Var(x) if cede && self.vars[*x].kind.owns() => v = self.own(v)?,
                TKind::Var(x) => root = Some(*x),
                TKind::Place(p) => root = p.var(),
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
                | TKind::Array(_)
                | TKind::Neg(_)
                | TKind::Not(_)
                | TKind::Chain(..) => {}
            }
        }
        let subject = Subject {
            hidden: self.hidden(ty),
            ty: Some(ty),
            root,
            span: v.span(),
        };
        Some((subject, v))
    }

    /// Il `match` di un valore che c'è o manca: il primo ramo se c'è.
    fn present_or_not(
        subject: &Subject,
        value: TExpr,
        result: Option<usize>,
        yes: TBlock,
        no: TBlock,
    ) -> TStmt {
        TStmt::Match(Box::new(TMatch {
            hoisted: Vec::new(),
            var: subject.hidden,
            owns: subject.root.is_none(),
            value,
            result,
            arms: vec![
                TArm {
                    keys: vec![1],
                    texts: Vec::new(),
                    body: yes,
                },
                TArm {
                    keys: Vec::new(),
                    texts: Vec::new(),
                    body: no,
                },
            ],
        }))
    }

    /// Il blocco di `else`, con `err` se è scritto. Ritorna anche se esce sempre.
    fn missing(
        &mut self,
        subject: &Subject,
        kind: Wrap,
        err: Option<&Ident>,
        body: &Block,
    ) -> (TBlock, bool) {
        let mark = self.scope.len();
        let mut out = Vec::new();
        if let Some(name) = err {
            if kind == Wrap::Optional {
                self.err_help(
                    "E0401",
                    name.span,
                    "un `T?` non ha un errore da leggere",
                    "scrivi `else { ... }`",
                );
                self.declare(name, None, VarKind::Let);
            } else {
                let slots = self.case_slots(subject, 0);
                out.push(self.payload_binding(subject, name, Type::Str, slots, false));
            }
        }
        let (body, returns) = self.block(body);
        self.close_scope(mark);
        out.extend(body);
        (out, returns)
    }

    /// I posti del valore del caso `case` del valore esaminato.
    fn case_slots(&self, subject: &Subject, case: usize) -> Vec<usize> {
        match subject.ty {
            Some(Type::Struct(s)) => self.structs[s].cases[case]
                .fields
                .first()
                .map_or_else(Vec::new, |f| f.2.clone()),
            _ => Vec::new(),
        }
    }

    /// `if let x = e { ... } else { ... }`.
    pub(super) fn if_let(
        &mut self,
        taken: &Taken<'_>,
        then: &Block,
        err: Option<&Ident>,
        els: Option<&Block>,
    ) -> (Option<TStmt>, bool) {
        let checked = self.optional_value(taken.value);
        let Some((value, kind, inner)) = checked else {
            let mark = self.scope.len();
            self.declare(taken.name, None, VarKind::Let);
            self.block(then);
            self.close_scope(mark);
            els.map(|b| self.block(b));
            return (None, false);
        };
        if taken.mutable {
            self.needs_temporary(&value);
        }
        let Some((subject, value)) = self.hold(value, false) else {
            return (None, false);
        };
        let mark = self.scope.len();
        let mut yes = Vec::new();
        if let Some(inner) = inner {
            let slots = self.case_slots(&subject, 1);
            yes.push(self.payload_binding(&subject, taken.name, inner, slots, taken.mutable));
        }
        let (body, yes_returns) = self.block(then);
        self.close_scope(mark);
        yes.extend(body);
        let (no, no_returns) = match els {
            Some(els) => self.missing(&subject, kind, err, els),
            None => (Vec::new(), false),
        };
        let stmt = Self::present_or_not(&subject, value, None, yes, no);
        (Some(stmt), yes_returns && no_returns)
    }

    /// `if var` e `while var` modificano il valore: dev'essere loro.
    fn needs_temporary(&mut self, value: &TExpr) {
        if matches!(value.kind, TKind::Var(_) | TKind::Place(_)) {
            let text = self.text(value.span()).to_string();
            self.err_help(
                "E0515",
                value.span(),
                format!("`var` vuole un valore senza nome, non `{text}`"),
                format!("scrivi `copy({text})`, o usa `let`"),
            );
        }
    }

    /// `while let x = e { ... }`: finisce quando il valore manca.
    pub(super) fn while_let(&mut self, taken: &Taken<'_>, body: &Block) -> Option<TStmt> {
        let checked = self.optional_value(taken.value);
        let Some((value, kind, inner)) = checked else {
            let mark = self.scope.len();
            self.declare(taken.name, None, VarKind::Let);
            self.loops += 1;
            self.block(body);
            self.loops -= 1;
            self.close_scope(mark);
            return None;
        };
        if kind == Wrap::Result {
            self.err_help(
                "E0704",
                taken.keyword,
                "un errore di un `T!` non si può ignorare in `while let`",
                "usa `while true` con `try` dentro il ciclo",
            );
        }
        if taken.mutable {
            self.needs_temporary(&value);
        }
        let (subject, value) = self.hold(value, false)?;
        let mark = self.scope.len();
        let mut yes = Vec::new();
        if let Some(inner) = inner {
            let slots = self.case_slots(&subject, 1);
            yes.push(self.payload_binding(&subject, taken.name, inner, slots, taken.mutable));
        }
        self.loops += 1;
        let (body, _) = self.block(body);
        self.loops -= 1;
        self.close_scope(mark);
        yes.extend(body);
        let step = Self::present_or_not(&subject, value, None, yes, vec![TStmt::Break]);
        let forever = TExpr {
            kind: TKind::Bool(true),
            ty: Some(BOOL),
            pos: taken.keyword.start,
            end: taken.keyword.end,
        };
        Some(TStmt::While(forever, vec![step]))
    }

    /// `let x = e else { ... }` e `let x = e else return`: il ramo senza valore
    /// deve uscire.
    pub(super) fn let_else(
        &mut self,
        taken: &Taken<'_>,
        annotation: Option<&TypeName>,
        err: Option<&Ident>,
        body: &Block,
    ) -> Option<TStmt> {
        let kind = if taken.mutable {
            VarKind::Var
        } else {
            VarKind::Let
        };
        let annotation = annotation.and_then(|t| self.resolve(t));
        let checked = self.optional_value(taken.value);
        let Some((value, wrap, Some(inner))) = checked else {
            self.block(body);
            self.declare(taken.name, None, kind);
            return None;
        };
        if let Some(want) = annotation {
            self.same(inner, want, taken.value.span);
        }
        // Un nome intero si cede; un campo o un elemento si presta.
        let (subject, value) = self.hold(value, true)?;
        let slots = self.case_slots(&subject, 1);
        let (no, _) = self.missing(&subject, wrap, err, body);
        if !matches::leaves(&no) {
            self.err_help(
                "E0705",
                taken.keyword,
                "il blocco di `else` deve uscire",
                "finiscilo con `return`, `break`, `continue`, `fail` o `panic(...)`",
            );
        }
        if let Some(root) = subject.root {
            // Il nome è un prestito del posto, dichiarato dopo il `match`. Con `var`
            // è già E0515, e il nome resta modificabile: non segue un E0507.
            let var = if taken.mutable {
                self.needs_temporary(&value);
                self.declare(taken.name, Some(inner), kind)
            } else {
                let var = self.declare(taken.name, Some(inner), VarKind::Borrow);
                self.vars[var].source = Some(root);
                var
            };
            let read = TExpr {
                kind: TKind::Payload {
                    var: subject.hidden,
                    slots,
                    take: false,
                },
                ty: Some(inner),
                pos: subject.span.start,
                end: subject.span.end,
            };
            self.after.push(TStmt::Borrow(var, read));
            return Some(Self::present_or_not(&subject, value, None, Vec::new(), no));
        }
        let var = self.declare(taken.name, Some(inner), kind);
        let read = TExpr {
            kind: TKind::Payload {
                var: subject.hidden,
                slots,
                take: self.is_container(inner),
            },
            ty: Some(inner),
            pos: subject.span.start,
            end: subject.span.end,
        };
        let yes = vec![TStmt::Assign {
            var,
            value: read,
            span: taken.name.span,
        }];
        Some(Self::present_or_not(&subject, value, Some(var), yes, no))
    }

    /// `f() else err { ... }` come istruzione: il valore, se c'è, si scarta.
    pub(super) fn call_else(
        &mut self,
        call: &Expr,
        err: Option<&Ident>,
        body: &Block,
    ) -> Option<TStmt> {
        let ExprKind::Call(name, args) = &call.kind else {
            self.expr(call);
            self.block(body);
            return None;
        };
        let checked = self.call(name, args, call.span);
        let Some((value, ty)) = checked.and_then(|v| v.ty.map(|t| (v, t))) else {
            self.block(body);
            return None;
        };
        let Some((kind, _)) = self.wrapper(ty).filter(|w| w.0 == Wrap::Result) else {
            let msg = format!("`{}` non può fallire", name.name);
            self.err("E0401", call.span, msg);
            self.block(body);
            return None;
        };
        let (subject, value) = self.hold(value, false)?;
        let (no, _) = self.missing(&subject, kind, err, body);
        Some(Self::present_or_not(&subject, value, None, Vec::new(), no))
    }

    /// `e else v`: un valore proprio in entrambi i casi.
    pub(super) fn or_else(&mut self, e: &Expr, other: &Expr, span: Span) -> Option<TExpr> {
        let checked = self.optional_value(e);
        let Some((value, _, Some(inner))) = checked else {
            self.expr(other);
            return None;
        };
        // Di un contenitore si cede un nome intero; un posto vuole `copy`.
        let value = self.own(value)?;
        let other = self.value(other, Some(inner));
        let other = other?;
        self.same(other.ty?, inner, span)?;
        let other = self.own(other)?;
        Some(TExpr {
            kind: TKind::Else(Box::new(value), Box::new(other)),
            ty: Some(inner),
            pos: span.start,
            end: span.end,
        })
    }

    /// Vero nel corpo di `main`, dove un errore che esce ferma il programma.
    fn in_main(&self) -> bool {
        self.ret.is_none() && self.names.get("main") == Some(&self.current)
    }

    /// `try e`: il valore, oppure la funzione esce con ciò che manca.
    pub(super) fn try_expr(&mut self, e: &Expr, span: Span) -> Option<TExpr> {
        if !self.pars.is_empty() {
            self.err("E0605", span, "`try` non può uscire da un `par for`");
            return None;
        }
        let (value, kind, inner) = self.optional_value(e)?;
        let same = match self.ret.and_then(|t| self.wrapper(t)) {
            Some((k, _)) => k == kind,
            None => kind == Wrap::Result && self.in_main(),
        };
        if !same {
            let what = match kind {
                Wrap::Optional => "?",
                Wrap::Result => "!",
            };
            let help = format!("la funzione deve restituire un `T{what}`, oppure usa `else`");
            self.err_help(
                "E0704",
                span,
                "`try` non può uscire da questa funzione",
                help,
            );
            return None;
        }
        // Di un contenitore si cede un nome intero; un posto vuole `copy`.
        let value = self.own(value)?;
        Some(TExpr {
            kind: TKind::Try(Box::new(value)),
            ty: inner,
            pos: span.start,
            end: span.end,
        })
    }

    /// `fail testo`: esce con un errore.
    pub(super) fn fail_stmt(&mut self, span: Span, text: &Expr) -> Option<TStmt> {
        let message = self.value(text, Some(Type::Str));
        let message = message.and_then(|m| {
            self.same(m.ty?, Type::Str, text.span)?;
            self.own(m)
        })?;
        if !self.pars.is_empty() {
            self.err("E0605", span, "`fail` non può uscire da un `par for`");
            return None;
        }
        let result = self
            .ret
            .filter(|&t| matches!(self.wrapper(t), Some((Wrap::Result, _))));
        if let Some(ret) = result {
            let error = self.variant_value(0, vec![message], ret, span);
            return Some(TStmt::Return(Some(error)));
        }
        if self.in_main() {
            return Some(TStmt::Call(TExpr {
                kind: TKind::Builtin(Builtin::Uncaught, vec![message]),
                ty: None,
                pos: span.start,
                end: span.end,
            }));
        }
        self.err_help(
            "E0704",
            span,
            "`fail` vale solo in una funzione che può fallire",
            "scrivi il ritorno come `-> T!`, o `-> !` senza valore",
        );
        None
    }

    /// Il ritorno di `-> !` che non dà errori.
    pub(super) fn succeed(&mut self, ret: Type, span: Span) -> TStmt {
        TStmt::Return(Some(self.variant_value(1, Vec::new(), ret, span)))
    }

    /// `x == none` e `x != none`.
    pub(super) fn is_none_test(&mut self, value: &Expr, not: bool, span: Span) -> Option<TExpr> {
        let v = self.expr(value)?;
        let ty = v.ty?;
        if !matches!(self.wrapper(ty), Some((Wrap::Optional, _))) {
            let msg = format!("`{}` non è mai `none`", self.type_name(ty));
            self.err("E0401", value.span, msg);
            return None;
        }
        let test = TExpr {
            kind: TKind::IsNone(Box::new(v)),
            ty: Some(BOOL),
            pos: span.start,
            end: span.end,
        };
        Some(if not {
            TExpr {
                kind: TKind::Not(Box::new(test)),
                ty: Some(BOOL),
                pos: span.start,
                end: span.end,
            }
        } else {
            test
        })
    }
}

/// Vero se `e` è la parola `none`.
pub(super) fn is_none(e: &Expr) -> bool {
    matches!(&bare(e).kind, ExprKind::Var(n) if n.name == "none")
}
