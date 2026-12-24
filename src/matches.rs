//! `match`: i rami, i nomi che dichiarano e la copertura di tutti i casi.
//!
//! Il valore esaminato va in una variabile nascosta. Se è un posto che contiene
//! array, i nomi dei rami ne sono prestiti; altrimenti il valore è del `match`,
//! e i nomi se lo dividono. `match` usato come valore diventa un `match` di
//! istruzioni: ogni ramo assegna la destinazione, o fa `return`.

use super::*;

/// Che cosa si fa del valore dei rami.
pub(super) enum Yield<'a> {
    /// `match` come istruzione.
    Nothing,
    /// `return match`, con la posizione dell'istruzione.
    Return(Span),
    Assign(&'a Expr),
    /// `let x = match` e `var x = match`.
    Bind {
        mutable: bool,
        name: &'a Ident,
        ty: Option<&'a TypeName>,
    },
}

/// Il valore esaminato.
pub(super) struct Subject {
    pub(super) hidden: usize,
    /// `None` se non si può esaminare: i rami si controllano lo stesso.
    pub(super) ty: Option<Type>,
    /// Di un posto preso in prestito, la sua radice.
    pub(super) root: Option<usize>,
    pub(super) span: Span,
}

/// La destinazione dei valori, controllata una volta sola.
enum Target {
    None,
    Return,
    Var(usize, Span),
    /// Un posto con indici già salvati: ogni ramo ne riceve una copia.
    Place(Place),
    /// La variabile si dichiara dopo i rami, con il loro tipo.
    Bind,
}

/// Che cosa copre un `match`.
#[derive(Default)]
struct Covered {
    keys: HashSet<i64>,
    texts: HashSet<Vec<u8>>,
    otherwise: Option<Span>,
}

/// Vero se il blocco non arriva mai in fondo: finisce con un salto.
pub(super) fn leaves(block: &[TStmt]) -> bool {
    match block.last() {
        Some(TStmt::Return(_) | TStmt::Break | TStmt::Continue) => true,
        Some(TStmt::Call(TExpr {
            kind: TKind::Builtin(Builtin::Panic | Builtin::Uncaught, _),
            ..
        })) => true,
        Some(TStmt::If(arms, Some(els))) => arms.iter().all(|a| leaves(&a.1)) && leaves(els),
        Some(TStmt::Match(m)) => m.arms.iter().all(|a| leaves(&a.body)),
        _ => false,
    }
}

impl Checker<'_> {
    /// Ritorna anche se ogni percorso finisce con `return`.
    pub(super) fn match_of(&mut self, m: &Match, yields: Yield<'_>) -> (Option<TStmt>, bool) {
        let value = self.expr(&m.value);
        let mut subject = Subject {
            hidden: 0,
            ty: None,
            root: None,
            span: m.value.span,
        };
        if let Some(ty) = value.as_ref().and_then(|v| v.ty) {
            let ok = match ty {
                Type::Struct(s) => !self.structs[s].cases.is_empty() && !self.structs[s].broken,
                Type::Scalar(s) => s != Scalar::F64,
                Type::Str => true,
                Type::Array(_) => false,
            };
            if ok {
                subject.ty = Some(ty);
            } else {
                let msg = format!(
                    "`match` works on `enum`, `i64`, `str` and `bool`, not on `{}`",
                    self.type_name(ty)
                );
                self.err("E0401", m.value.span, msg);
            }
        }
        if let Some(v) = value.as_ref().filter(|_| subject.ty.is_some()) {
            if subject.ty.is_some_and(|t| self.is_container(t)) {
                subject.root = match &v.kind {
                    TKind::Var(x) => Some(*x),
                    TKind::Place(p) => p.var(),
                    _ => None,
                };
            }
        }
        subject.hidden = self.hidden(subject.ty.unwrap_or(I64));

        // La destinazione si controlla prima dei rami, dove i loro nomi non ci sono.
        let mut want = None;
        let mut hoisted = Vec::new();
        let target = match &yields {
            Yield::Nothing => Target::None,
            Yield::Return(span) => {
                if !self.pars.is_empty() {
                    self.err("E0605", *span, "`return` is not allowed in a `par for`");
                } else if self.ret.is_none() {
                    self.err("E0604", *span, "this function does not return a value");
                }
                want = self.ret;
                Target::Return
            }
            Yield::Assign(target) => {
                if let ExprKind::Var(name) = &target.kind {
                    match self.var_target(name) {
                        Some((var, ty)) => {
                            want = Some(ty);
                            Target::Var(var, name.span)
                        }
                        None => Target::None,
                    }
                } else {
                    match self.place(target) {
                        Some((mut place, ty)) if self.writable(&place) => {
                            want = Some(ty);
                            hoisted = self.save_indices(&mut place);
                            Target::Place(place)
                        }
                        _ => Target::None,
                    }
                }
            }
            Yield::Bind { ty, .. } => {
                // Il tipo scritto vale per tutti i rami.
                want = ty.and_then(|ty| self.resolve(ty));
                Target::Bind
            }
        };
        // Chi cambia sta da solo nell'istruzione, destinazione compresa.
        if let (Some(v), Target::Var(var, _)) = (value.as_ref(), &target) {
            self.not_in(v, *var);
        }
        if let Target::Place(place) = &target {
            // Fra indici e valore esaminato ci pensa la regola sull'intestazione.
            if let Some(var) = place.var() {
                let all = value.iter().chain(hoisted.iter().map(|h| &h.1));
                all.for_each(|v| self.not_in(v, var));
            }
        }
        let is_value = !matches!(yields, Yield::Nothing);

        let mut covered = Covered::default();
        let mut arms = Vec::with_capacity(m.arms.len());
        // I valori di `let x = match`, da assegnare quando `x` esiste.
        let mut values: Vec<(usize, TExpr)> = Vec::new();
        let target = &target;
        let mut returns = true;
        let mut valid = true;
        for arm in &m.arms {
            let mark = self.scope.len();
            let mut body = Vec::new();
            let (mut keys, mut texts) = (Vec::new(), Vec::new());
            valid &= self
                .pattern(
                    arm,
                    &subject,
                    &mut covered,
                    (&mut keys, &mut texts),
                    &mut body,
                )
                .is_some();
            let mut value = None;
            match &arm.body {
                ArmBody::Block(b) => {
                    let (b, ends) = self.block(b);
                    returns &= ends;
                    if is_value && !leaves(&b) {
                        self.no_value(arm.span);
                    }
                    body.extend(b);
                }
                ArmBody::Stmt(s) => {
                    let ends = self.stmt_into(s, &mut body);
                    returns &= ends;
                    if is_value && !jumps(s) {
                        self.no_value(arm.span);
                    }
                }
                ArmBody::Expr(e) if !is_value => {
                    returns = false;
                    if matches!(e.kind, ExprKind::Call(..)) {
                        body.extend(self.call_stmt(e));
                    } else {
                        self.expr(e);
                        self.err_help(
                            "E0405",
                            e.span,
                            "the value of this arm is not used",
                            "write a statement, or use the `match` as a value",
                        );
                    }
                }
                ArmBody::Expr(e) => {
                    returns = false;
                    let v = self.value(e, want);
                    if let Some(ty) = v.as_ref().and_then(|v| v.ty) {
                        let want = *want.get_or_insert(ty);
                        if self.same(ty, want, e.span).is_some() {
                            value = v.and_then(|v| self.own(v));
                        }
                    }
                }
            }
            self.close_scope(mark);
            if let Some(v) = value {
                match target {
                    Target::None => {}
                    Target::Return => body.push(TStmt::Return(Some(v))),
                    Target::Var(var, span) => body.push(TStmt::Assign {
                        var: *var,
                        value: v,
                        span: *span,
                    }),
                    Target::Place(place) => body.push(TStmt::Store {
                        place: Box::new(copy_place(place)),
                        value: v,
                        hoisted: Vec::new(),
                    }),
                    Target::Bind => values.push((arms.len(), v)),
                }
            }
            arms.push(TArm { keys, texts, body });
        }
        if let Some(ty) = subject.ty.filter(|_| valid) {
            self.exhaustive(m, ty, &covered);
        }

        let mut result = None;
        if let Yield::Bind { mutable, name, .. } = yields {
            let kind = if mutable { VarKind::Var } else { VarKind::Let };
            let var = self.declare(name, want, kind);
            if values.is_empty() && !m.arms.is_empty() && returns {
                self.err(
                    "E0409",
                    m.keyword,
                    "no arm gives a value: the type is not known",
                );
            }
            for (arm, v) in values {
                arms[arm].body.push(TStmt::Assign {
                    var,
                    value: v,
                    span: name.span,
                });
            }
            result = Some(var);
            returns = false;
        }
        let owns = subject.root.is_none();
        let stmt = value.filter(|_| subject.ty.is_some()).map(|value| {
            TStmt::Match(Box::new(TMatch {
                hoisted,
                var: subject.hidden,
                value,
                owns,
                result,
                arms,
            }))
        });
        (stmt, returns || matches!(target, Target::Return))
    }

    /// Gli indici della destinazione si calcolano prima del valore, come in ogni
    /// assegnazione: in variabili nascoste, che poi i rami leggono.
    fn save_indices(&mut self, place: &mut Place) -> Vec<(usize, TExpr)> {
        let mut saved = Vec::new();
        for step in &mut place.steps {
            let StepKind::Index(index) = &mut step.kind else {
                continue;
            };
            if matches!(index.kind, TKind::Int(_)) {
                continue;
            }
            let hidden = self.hidden(I64);
            let read = Box::new(TExpr {
                kind: TKind::Var(hidden),
                ty: Some(I64),
                pos: index.pos,
                end: index.end,
            });
            saved.push((hidden, *std::mem::replace(index, read)));
        }
        saved
    }

    fn no_value(&mut self, span: Span) {
        self.err_help(
            "E0401",
            span,
            "this arm does not give a value",
            "write an expression, or leave with `return`, `break` or `continue`",
        );
    }

    /// E0506: `var`, destinazione del `match`, non si cambia nel valore esaminato.
    fn not_in(&mut self, value: &TExpr, var: usize) {
        let mut at = None;
        value.accesses(&mut |v, access, span| {
            if v == var && matches!(access, Access::Mut | Access::Move) {
                at.get_or_insert(span);
            }
        });
        if let Some(span) = at {
            let n = self.vars[var].name.clone();
            self.err_help(
                "E0506",
                span,
                format!("`{n}` is passed with `mut` and appears elsewhere in the same statement"),
                "first compute the value to examine with `let`",
            );
        }
    }

    /// Le etichette di un ramo e le istruzioni che danno un valore ai suoi nomi.
    fn pattern(
        &mut self,
        arm: &Arm,
        subject: &Subject,
        covered: &mut Covered,
        (keys, texts): (&mut Vec<i64>, &mut Vec<Vec<u8>>),
        body: &mut TBlock,
    ) -> Option<()> {
        match &arm.pattern {
            Pattern::Else => {
                if covered.otherwise.replace(arm.span).is_some() {
                    self.err("E0309", arm.span, "there is already an `else`");
                    return None;
                }
                Some(())
            }
            Pattern::Literals(literals) => {
                let ty = subject.ty?;
                if matches!(ty, Type::Struct(_)) {
                    self.err(
                        "E0401",
                        arm.span,
                        "for an `enum` write the names of the cases",
                    );
                    return None;
                }
                for l in literals {
                    let v = self.expr(l)?;
                    self.same(v.ty?, ty, l.span)?;
                    let new = match v.kind {
                        TKind::Int(k) => {
                            keys.push(k);
                            covered.keys.insert(k)
                        }
                        TKind::Bool(b) => {
                            keys.push(i64::from(b));
                            covered.keys.insert(i64::from(b))
                        }
                        TKind::Str(s) => {
                            texts.push(s.clone());
                            covered.texts.insert(s)
                        }
                        _ => {
                            self.err("E0401", l.span, "a literal is needed here");
                            return None;
                        }
                    };
                    if !new {
                        self.err("E0309", l.span, "value already covered by an arm");
                        return None;
                    }
                }
                Some(())
            }
            Pattern::Cases { names, bindings } => {
                self.cases(names, bindings.as_deref(), subject, covered, keys, body)
            }
        }
    }

    fn cases(
        &mut self,
        names: &[Ident],
        bindings: Option<&[Ident]>,
        subject: &Subject,
        covered: &mut Covered,
        keys: &mut Vec<i64>,
        body: &mut TBlock,
    ) -> Option<()> {
        let s = match subject.ty {
            Some(Type::Struct(s)) => Some(s),
            Some(t) => {
                let msg = format!("for `{}` write literals, not cases", self.type_name(t));
                self.err("E0401", names[0].span, msg);
                None
            }
            None => None,
        };
        let mut fields = Vec::new();
        let mut ok = s.is_some();
        for name in names {
            let Some(s) = s else { break };
            let Some(k) = self.structs[s]
                .cases
                .iter()
                .position(|c| c.name == name.name)
            else {
                let msg = format!("`{}` has no case `{}`", self.structs[s].name, name.name);
                self.err("E0308", name.span, msg);
                ok = false;
                continue;
            };
            if !covered.keys.insert(k as i64) {
                let msg = format!("the case `{}` is already covered by an arm", name.name);
                self.err("E0309", name.span, msg);
                ok = false;
                continue;
            }
            keys.push(k as i64);
            let case = &self.structs[s].cases[k].fields;
            let count = case.len();
            let written = bindings.map_or(0, <[Ident]>::len);
            if written != count {
                let list: Vec<&str> = case.iter().map(|f| f.0.as_str()).collect();
                let help = if count == 0 {
                    format!("write `{} => ...`", name.name)
                } else {
                    format!("write `{}({}) => ...`", name.name, list.join(", "))
                };
                let fields = if count == 1 { "field" } else { "fields" };
                let msg = format!(
                    "the case `{}` has {count} {fields}, {written} written here",
                    name.name
                );
                self.err_help("E0402", name.span, msg, help);
                ok = false;
                continue;
            }
            fields = case.iter().map(|f| (f.1, f.2.clone())).collect();
        }
        // I nomi si dichiarano anche dopo un errore, per non farne seguire altri.
        for (i, name) in bindings.unwrap_or_default().iter().enumerate() {
            if name.name == "_" {
                continue;
            }
            let Some((ty, slots)) = fields.get(i).cloned() else {
                self.declare(name, None, VarKind::Let);
                continue;
            };
            let stmt = self.payload_binding(subject, name, ty, slots, false);
            body.push(stmt);
        }
        ok.then_some(())
    }

    /// `name`, se si può dichiarare; altrimenti un nome libero simile.
    fn binding_name(&self, name: &str) -> String {
        let taken = builtin(name).is_some()
            || self.visible.contains_key(name)
            || self.names.contains_key(name)
            || self.struct_names.contains_key(name);
        if taken {
            self.unused_name(name)
        } else {
            name.to_string()
        }
    }

    /// Il nome `name` per il valore nei posti `slots` del valore esaminato: un
    /// prestito se viene da un posto e contiene array, altrimenti un valore suo.
    pub(super) fn payload_binding(
        &mut self,
        subject: &Subject,
        name: &Ident,
        ty: Type,
        slots: Vec<usize>,
        mutable: bool,
    ) -> TStmt {
        // `var` su un posto è già E0515: il nome resta modificabile, così non
        // segue un E0507.
        let borrowed = subject.root.is_some() && self.is_container(ty) && !mutable;
        let kind = match (borrowed, mutable) {
            (true, _) => VarKind::Borrow,
            (false, true) => VarKind::Var,
            (false, false) => VarKind::Let,
        };
        let var = self.declare(name, Some(ty), kind);
        if !mutable {
            self.arm_names.insert(var);
        }
        let read = TExpr {
            kind: TKind::Payload {
                var: subject.hidden,
                slots,
                take: subject.root.is_none() && self.is_container(ty),
            },
            ty: Some(ty),
            pos: subject.span.start,
            end: subject.span.end,
        };
        if borrowed {
            self.vars[var].source = subject.root;
            TStmt::Borrow(var, read)
        } else {
            TStmt::Let(var, read)
        }
    }

    /// E0701 se manca qualche valore, E0702 se `else` non può scattare.
    fn exhaustive(&mut self, m: &Match, ty: Type, covered: &Covered) {
        // (il ramo da aggiungere) per ogni valore che manca, se si possono elencare.
        let missing: Option<Vec<String>> = match ty {
            Type::Struct(s) => Some(
                self.structs[s]
                    .cases
                    .iter()
                    .enumerate()
                    .filter(|(k, _)| !covered.keys.contains(&(*k as i64)))
                    .map(|(_, case)| {
                        // Un nome di campo già in uso non si può ridichiarare.
                        let names: Vec<String> = case
                            .fields
                            .iter()
                            .map(|f| self.binding_name(&f.0))
                            .collect();
                        if names.is_empty() {
                            format!("{} => ...", case.name)
                        } else {
                            format!("{}({}) => ...", case.name, names.join(", "))
                        }
                    })
                    .collect(),
            ),
            Type::Scalar(Scalar::Bool) => Some(
                [(0, "false => ..."), (1, "true => ...")]
                    .iter()
                    .filter(|(k, _)| !covered.keys.contains(k))
                    .map(|(_, arm)| arm.to_string())
                    .collect(),
            ),
            _ => None,
        };
        match (missing, covered.otherwise) {
            (Some(missing), Some(span)) if missing.is_empty() => self.err_help(
                "E0702",
                span,
                "this `else` can never run: all the cases are there",
                "remove it",
            ),
            (Some(missing), None) if !missing.is_empty() => {
                let help = format!("add the arms:\n    {}", missing.join("\n    "));
                self.err_help(
                    "E0701",
                    m.keyword,
                    "the `match` is missing some cases",
                    help,
                );
            }
            (None, None) => self.err_help(
                "E0701",
                m.keyword,
                "`else` is missing: the possible values cannot all be listed",
                "add the arm `else => ...`",
            ),
            _ => {}
        }
    }
}
