//! Generatore di programmi koli casuali, deterministico dato il seme.
//! Ogni programma è ben tipato e termina: cicli limitati, chiamate senza cicli
//! tranne una ricorsione a profondità fissa. Alcuni finiscono in trap.

use std::fmt::Write;

struct Rng(u64);

impl Rng {
    /// xorshift64*
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }

    fn chance(&mut self, percent: u64) -> bool {
        self.below(100) < percent
    }

    fn pick<'a>(&mut self, v: &'a [String]) -> &'a str {
        &v[self.below(v.len() as u64) as usize]
    }
}

#[derive(Clone, Default)]
struct Scope {
    /// Scalari `i64` leggibili.
    ints: Vec<String>,
    /// Scalari `i64` assegnabili.
    vars: Vec<String>,
    /// Array `[i64]` leggibili, mai vuoti.
    arrays: Vec<String>,
    /// Array scrivibili, passabili con `mut`.
    writable: Vec<String>,
    /// Array `var` della funzione, riassegnabili, con `push` e `pop`.
    owned: Vec<String>,
    /// Variabili struct `R` leggibili e, fra queste, quelle modificabili.
    recs: Vec<String>,
    recs_var: Vec<String>,
    /// Array `[R]` leggibili, mai vuoti, e quelli `var` della funzione.
    tables: Vec<String>,
    tables_owned: Vec<String>,
    /// Stringhe `var`, mai vuote.
    strs: Vec<String>,
    /// Array `[str]` e struct `T` con stringhe, con i loro array, mai vuoti.
    lists: Vec<String>,
    lists_owned: Vec<String>,
    named: Vec<String>,
    named_tables: Vec<String>,
    /// Quelli fra i precedenti dichiarati qui, quindi modificabili.
    named_var: Vec<String>,
    tables_var: Vec<String>,
    /// `var` di tipo `[[i64]]`, con almeno una riga e righe mai vuote.
    grids: Vec<String>,
    /// `var` di tipo `B`, una struct con array che contiene sé stessa.
    trees: Vec<String>,
    /// `var` di tipo `M`, passate con `mut`.
    muts: Vec<String>,
    /// `var` di tipo `Sh` e `[Sh]`.
    shapes: Vec<String>,
    shape_lists: Vec<String>,
}

/// Stringhe, anche dentro struct; `poke` sovrascrive un elemento mentre lo si usa.
const TEXT: &str = "struct T { name: str, tag: str, n: i64 }
fn cut(s: str) -> str {
if len(s) > 40 {
return slice(s, 0, 40)
}
return s
}
fn ids(s: str) -> str {
return s
}
fn idt(t: T) -> T {
return t
}
fn mkt(v: i64) -> T {
let n = to_str(v % 100)
return T(name: \"n\" + n, tag: n, n: v % 1000)
}
fn poke(l: mut [str], v: str) -> str {
l[0] = cut(v + \"!\")
return \"?\" + v
}
fn joined(l: [str]) -> str {
var s = \"\"
for i in 0..len(l) {
s = cut(s) + l[i]
}
return s
}";

/// `P` e `Q` tornano nei registri, `R` (5 campi) dal puntatore nascosto.
const STRUCTS: &str = "struct P { a: i64, b: f64, c: bool }
struct Q { p: P, n: i64 }
struct R { q: Q, m: i64 }
fn mkp(v: i64) -> P {
return P(a: v % 1000, b: to_f64(v % 100) / 4.0, c: v % 2 == 0)
}
fn mkq(v: i64) -> Q {
return Q(p: mkp(v + 1), n: v % 1000)
}
fn mkr(v: i64) -> R {
return R(q: mkq(v), m: v % 100)
}
fn bump(r: R, d: i64) -> R {
var w = r
w.q.p.a = (w.q.p.a + d % 1000) % 100000
w.q.p.c = not w.q.p.c
w.m = (w.m + 1) % 1000
return w
}
fn rtot(r: R) -> i64 {
var t = r.q.p.a % 1000 + r.q.n % 1000 + r.m % 1000 + to_i64(r.q.p.b)
if r.q.p.c {
t = t + 1
}
return t
}
fn tsum(v: [R]) -> i64 {
var t = 0
for i in 0..len(v) {
t = (t + rtot(v[i])) % 100000
}
return t
}
fn edit(v: mut [R], d: i64) {
for i in 0..len(v) {
v[i].q.n = (v[i].q.n + d % 1000) % 1000
}
}";

/// Contenitori annidati: griglie e alberi.
const NESTED: &str = "struct B { vals: [i64], name: str, kids: [B] }
fn bsum(t: B) -> i64 {
var s = len(t.name)
for v in t.vals {
s = (s * 7 + v) % 100000
}
for k in t.kids {
s = (s * 3 + bsum(k)) % 100000
}
return s
}
fn gsum(g: [[i64]]) -> i64 {
var s = 0
for row in g {
s = (s * 3 + len(row)) % 100000
for v in row {
s = (s + v) % 100000
}
}
return s
}
fn gset(g: mut [[i64]], v: i64) {
for i in 0..len(g) {
g[i][0] = (g[i][0] + v % 1000) % 100000
}
}
fn mkrow(n: i64) -> [i64] {
var a = [n % 100]
for i in 0..(n % 3 + 3) % 3 {
push(mut a, i * n % 100)
}
return a
}";

/// `mut` di ogni tipo: scalari, stringhe, struct e array annidati, con
/// ricorsione, ricorsione mutua in cui solo una delle due fa crescere, ritorni
/// anticipati e più valori restituiti di quanti stiano nei registri.
const MUTS: &str = "struct M { a: [i64], s: str, n: i64, g: [[i64]], on: bool, f: f64 }
fn mn(n: mut i64, d: i64) {
if d % 7 == 0 {
return
}
n = (n * 3 + d % 1000) % 100000
}
fn mx(x: mut f64, b: mut bool, d: i64) {
if b {
x = x * 0.5
b = false
return
}
x = x + to_f64(d % 100)
b = true
}
fn mflip(b: mut bool) {
b = not b
}
fn ms(s: mut str, k: i64) {
if len(s) > 40 {
s = slice(s, 0, 3)
return
}
for i in 0..(k % 4 + 4) % 4 {
s += \"ab\"
if i == 1 {
return
}
}
s = s + to_str(k % 10)
}
fn mg(a: mut [i64], k: i64) {
if len(a) > 12 {
a = [k % 100]
return
}
if k % 3 == 0 and len(a) > 1 {
let t = pop(mut a)
a[0] = (a[0] + t) % 100000
return
}
push(mut a, k % 1000)
}
fn mr(a: mut [i64], k: i64) {
if k <= 0 {
return
}
mg(mut a, k)
mr(mut a, k - 1)
}
fn me(a: mut [i64], k: i64) {
if k > 0 {
mo(mut a, k - 1)
}
}
fn mo(a: mut [i64], k: i64) {
mg(mut a, k)
if k > 0 {
me(mut a, k - 1)
}
}
fn mm(m: mut M, k: i64) -> i64 {
if k % 11 == 0 {
m = M(a: [k % 10], s: \"un valore tutto nuovo\", n: 1, g: [[1]], on: true, f: 0.5)
return 1
}
mg(mut m.a, k)
ms(mut m.s, k)
mn(mut m.n, k)
var x = m.f
var b = m.on
mx(mut x, mut b, k)
m.f = x
m.on = b
let last = len(m.g) - 1
mg(mut m.g[last], k)
if len(m.g) > 3 {
pop(mut m.g)
return 2
}
push(mut m.g, [k % 10])
return 3
}
fn mfive(n: mut i64, x: mut f64, b: mut bool, s: mut str, a: mut [i64], k: i64) -> i64 {
mn(mut n, k)
mx(mut x, mut b, k)
if k % 5 == 0 {
a = [n % 100, k % 100]
return 7
}
ms(mut s, k)
mg(mut a, k)
return n % 1000
}
fn msum(m: M) -> i64 {
var t = m.n % 1000 + len(m.s) + to_i64(m.f) % 1000
if m.on {
t += 1
}
for v in m.a {
t = (t * 3 + v) % 100000
}
for row in m.g {
for v in row {
t = (t * 5 + v) % 100000
}
}
return t
}";

/// `enum` e `match`: casi con campi di ogni classe, uno di più di quattro casi
/// senza campi, valori, prestiti, nomi ceduti e uscite dai rami.
/// Parametri `own`: la funzione tiene il valore, lo cede o lo libera.
const OWNS: &str = "fn own_push(a: own [i64], k: i64) -> [i64] {
if k % 3 == 0 {
return a
}
push(mut a, k % 100)
return a
}
fn own_text(a: own [str], s: own str, k: i64) -> i64 {
s += \"x\"
if k % 2 == 0 {
return len(s)
}
push(mut a, s)
return len(a) + len(s)
}";

/// `T?`: valori che mancano, di scalari e di contenitori.
const MAYBE: &str = "fn oget(a: [i64], i: i64) -> i64? {
if i < 0 or i >= len(a) {
return none
}
return a[i]
}
fn oitem(k: i64) -> [str]? {
if k % 3 == 0 {
return none
}
return [\"elemento abbastanza lungo \" + to_str(k % 100)]
}
struct Held {
item: [str]?,
n: i64?,
}";

/// `T!` e `-> !`: `try` a metà di un letterale, di argomenti già calcolati e di
/// cicli che possiedono valori.
const FALLIBLE: &str = "fn rcheck(k: i64) -> str! {
if k % 4 == 0 {
fail \"errore abbastanza lungo \" + to_str(k % 10)
}
return \"valore abbastanza lungo \" + to_str(k % 100)
}
fn rlit(k: i64) -> [str]! {
return [try rcheck(k), try rcheck(k + 1) + \"!\", try rcheck(k + 2)]
}
fn rjoin(a: own [str], b: str) -> i64 {
return len(a) + len(b)
}
fn rsum(k: i64) -> i64! {
var t = 0
var held = [\"una riga da tenere viva abbastanza\"]
for w in [[\"a\"], [\"bb\", \"ccc\"]] {
for x in w {
t += rjoin(copy(held), try rcheck(k + len(x)))
}
push(mut held, \"altra riga lunga \" + to_str(t % 10))
}
return t
}
fn rput(a: mut [str], k: i64) -> ! {
push(mut a, try rcheck(k))
try rmore(mut a, k + 1)
}
fn rmore(a: mut [str], k: i64) -> ! {
push(mut a, try rcheck(k))
}";

const SHAPES: &str = "enum Kind { k0, k1, k2, k3, k4, k5 }
enum Sh { none, num(n: i64), pair(a: i64, b: f64, c: bool), txt(s: str), bag(v: [i64], s: str), nest(inner: Kind, t: [str]) }
fn kn(k: Kind) -> Kind {
return match k {
k0 => Kind.k1
k1 => Kind.k2
k2 => Kind.k3
k3 => Kind.k4
k4 => Kind.k5
k5 => Kind.k0
}
}
fn kv(k: Kind) -> i64 {
match k {
k0, k1 => return 1
k2 => return 2
k3 => return 3
k4 => return 5
else => return 7
}
}
fn mksh(k: i64) -> Sh {
match (k % 7 + 7) % 7 {
0 => return Sh.none
1 => return Sh.num(k % 1000)
2 => return Sh.pair(k % 100, to_f64(k % 100) / 4.0, k % 2 == 0)
3 => return Sh.txt(\"testo abbastanza lungo \" + to_str(k % 10))
4 => return Sh.bag(mkrow(k), \"etichetta lunga di prova\")
5 => return Sh.nest(Kind.k2, [\"uno\", \"un secondo pezzo lungo\"])
else => return Sh.nest(kn(Kind.k5), [])
}
}
fn shsum(x: Sh) -> i64 {
return match x {
none => 1
num(n) => n
pair(a, b, c) => {
var t = a + to_i64(b)
if c {
t += 1
}
return t
}
txt(s) => len(s)
bag(v, s) => v[0] + v[len(v) - 1] + len(s)
nest(inner, t) => kv(inner) + len(t)
}
}
fn shset(x: mut Sh, k: i64) {
if k % 5 == 0 {
return
}
x = mksh(k)
}";

struct Gen {
    rng: Rng,
    /// Quello delle chiamate con `mut`.
    mut_rng: Rng,
    /// Quello di `enum` e `match`.
    enum_rng: Rng,
    /// Quello della libreria, di `own` e di `T?` e `T!`.
    lib_rng: Rng,
    /// Quello delle forme degli interventi di velocità.
    speed_rng: Rng,
    out: String,
    names: u32,
    /// Ammette operazioni che possono finire in trap.
    danger: bool,
    leaves: u64,
    /// Funzioni `f0..` già definite, chiamabili.
    funcs: u64,
}

/// Dove si trova l'istruzione da generare.
#[derive(Clone, Copy)]
struct At {
    depth: u32,
    in_loop: bool,
    /// Dentro un `par for`: niente `print`, `return` e `break` esterno.
    in_par: bool,
    /// Il tipo di `return` della funzione.
    ret: Ret,
}

#[derive(Clone, Copy, PartialEq)]
enum Ret {
    Int,
    Void,
}

impl Gen {
    fn name(&mut self, prefix: &str) -> String {
        self.names += 1;
        // `i64` e `f64` sono tipi, non nomi.
        if self.names == 64 && (prefix == "i" || prefix == "f") {
            self.names += 1;
        }
        format!("{prefix}{}", self.names)
    }

    fn line(&mut self, s: impl AsRef<str>) {
        let _ = writeln!(self.out, "{}", s.as_ref());
    }

    fn literal(&mut self) -> String {
        // Lunghezze intorno a 8 e a 15 byte, dove la stringa passa da una parola a due e a un blocco.
        let all = [
            "a",
            "bc",
            "\\n",
            "è",
            "x y",
            "0",
            "-7",
            "2.5",
            "\\\"",
            "seisei",
            "settebi",
            "otto-byt",
            "novebytes",
            "quattordici-by",
            "quindici-byte-q",
            "sedici-byte-sedi",
        ];
        format!("\"{}\"", all[self.rng.below(all.len() as u64) as usize])
    }

    /// Un'espressione `str` non vuota, breve.
    fn text(&mut self, s: &Scope, depth: u32) -> String {
        if depth == 0 || self.rng.chance(30) {
            return match self.rng.below(4) {
                0 | 1 if !s.strs.is_empty() => self.rng.pick(&s.strs).to_string(),
                2 if !s.named.is_empty() => format!("{}.name", self.rng.pick(&s.named)),
                _ => self.literal(),
            };
        }
        match self.rng.below(8) {
            0 | 1 => {
                let a = self.text(s, depth - 1);
                let b = self.text(s, depth - 1);
                format!("{a} + {b}")
            }
            2 => format!("to_str({})", self.expr(s, 1)),
            3 => format!("ids({})", self.text(s, depth - 1)),
            4 if !s.strs.is_empty() => {
                let z = self.rng.pick(&s.strs).to_string();
                if self.danger && self.rng.chance(5) {
                    format!("slice({z}, 0, 30)")
                } else {
                    format!("slice({z}, 0, (len({z}) + 1) / 2)")
                }
            }
            5 if !s.lists.is_empty() => {
                let l = self.rng.pick(&s.lists).to_string();
                let i = self.index(s, &l);
                format!("{l}[{i}]")
            }
            6 if !s.named_tables.is_empty() => {
                let t = self.rng.pick(&s.named_tables).to_string();
                let i = self.index(s, &t);
                let field = if self.rng.chance(50) { "name" } else { "tag" };
                format!("{t}[{i}].{field}")
            }
            _ => format!("cut({})", self.text(s, depth - 1)),
        }
    }

    fn text_stmt(&mut self, s: &mut Scope) {
        match self.rng.below(12) {
            0 | 1 => {
                let e = self.text(s, 2);
                let z = self.name("z");
                self.line(format!("var {z} = {e}"));
                s.strs.push(z);
            }
            // Accodamento, anche di sé stessa.
            2 | 3 if !s.strs.is_empty() => {
                let z = self.rng.pick(&s.strs).to_string();
                let a = self.text(s, 1);
                let tail = match self.rng.below(4) {
                    0 => format!("{a} + {z}"),
                    1 => format!("{z} + {a}"),
                    2 => format!("ids({z})"),
                    _ => a,
                };
                self.line(format!("if len({z}) < 80 {{\n{z} = {z} + {tail}\n}}"));
            }
            4 => {
                let len = 1 + self.rng.below(4);
                let e = self.text(s, 2);
                let l = self.name("zl");
                if self.rng.chance(60) {
                    self.line(format!("var {l} = array({len}, {e})"));
                } else {
                    let k = self.name("ix");
                    self.line(format!("var {l} = array(0, {e})"));
                    self.line(format!(
                        "for {k} in 0..{len} {{\npush(mut {l}, to_str({k}) + {e})\n}}"
                    ));
                }
                s.lists.push(l.clone());
                s.lists_owned.push(l);
            }
            5 if !s.lists_owned.is_empty() => {
                let l = self.rng.pick(&s.lists_owned).to_string();
                let without = s.without(&l);
                let e = self.text(&without, 2);
                let i = self.index(s, &l);
                match self.rng.below(5) {
                    0 => self.line(format!("push(mut {l}, {e})")),
                    1 => self.line(format!("{l}[{i}] = cut({e})")),
                    2 => self.line(format!("{l}[{i}] = {l}[0]")),
                    3 => {
                        let z = self.name("z");
                        self.line(format!("var {z} = \"-\""));
                        self.line(format!("if len({l}) > 1 {{\n{z} = pop(mut {l})\n}}"));
                        s.strs.push(z);
                    }
                    // La lettura, salvata, sopravvive alla chiamata che sovrascrive.
                    _ => {
                        let z = self.name("z");
                        let h = self.name("h");
                        let v = self.text(&without, 1);
                        self.line(format!("let {h} = {l}[0]"));
                        self.line(format!("var {z} = cut({h} + poke(mut {l}, {v}))"));
                        s.strs.push(z);
                    }
                }
            }
            6 => {
                let e = self.expr(s, 1);
                let u = self.name("u");
                self.line(format!("var {u} = mkt({e})"));
                if self.rng.chance(40) {
                    let text = self.text(s, 2);
                    self.line(format!("{u}.name = cut({text})"));
                }
                s.named.push(u.clone());
                s.named_var.push(u);
            }
            7 if !s.named_var.is_empty() => {
                let u = self.rng.pick(&s.named_var).to_string();
                let e = self.text(s, 2);
                match self.rng.below(3) {
                    0 => self.line(format!("{u}.name = cut({e})")),
                    1 => self.line(format!("{u}.tag = {u}.name")),
                    _ => self.line(format!("{u} = idt({u})")),
                }
            }
            8 if !s.named.is_empty() => {
                let u = self.rng.pick(&s.named).to_string();
                let t = self.name("uu");
                let len = 1 + self.rng.below(4);
                self.line(format!("var {t} = array({len}, {u})"));
                s.named_tables.push(t.clone());
                s.tables_var.push(t);
            }
            9 if !s.tables_var.is_empty() => {
                let t = self.rng.pick(&s.tables_var).to_string();
                let i = self.index(s, &t);
                let without = s.without(&t);
                let e = self.text(&without, 2);
                match self.rng.below(3) {
                    0 => self.line(format!("{t}[{i}].name = cut({e})")),
                    1 => self.line(format!("{t}[{i}] = {t}[0]")),
                    _ => {
                        let u = self.name("u");
                        self.line(format!("var {u} = {t}[{i}]"));
                        s.named.push(u.clone());
                        s.named_var.push(u);
                    }
                }
            }
            10 => {
                let a = self.text(s, 2);
                let b = self.text(s, 2);
                let op = ["==", "!=", "<", "<=", ">", ">="][self.rng.below(6) as usize];
                let v = self.name("v");
                self.line(format!("var {v} = 0"));
                self.line(format!("if {a} {op} {b} {{\n{v} = 1\n}}"));
                s.ints.push(v);
            }
            _ => {
                let a = self.text(s, 2);
                let e = self.expr(s, 1);
                let v = self.name("v");
                self.line(format!(
                    "let {v} = (parse_i64({a}) else {e}) % 1000 + len({a})"
                ));
                s.ints.push(v);
            }
        }
    }

    fn atom(&mut self, s: &Scope) -> String {
        if self.rng.chance(4) {
            return ["'a'", "'0'", "'\\n'", "' '", "'\\''"][self.rng.below(5) as usize].to_string();
        }
        if !s.strs.is_empty() && self.rng.chance(8) {
            let z = self.rng.pick(&s.strs).to_string();
            return match self.rng.below(3) {
                0 => format!("len({z})"),
                1 => format!("(parse_i64({z}) else 3) % 1000"),
                _ => format!("{z}[len({z}) - 1]"),
            };
        }
        if !s.recs.is_empty() && self.rng.chance(12) {
            let r = self.rng.pick(&s.recs).to_string();
            return match self.rng.below(3) {
                0 => format!("rtot({r})"),
                1 => format!("{r}.q.p.a"),
                _ => format!("{r}.m"),
            };
        }
        if !s.tables.is_empty() && self.rng.chance(10) {
            let t = self.rng.pick(&s.tables).to_string();
            if self.rng.chance(25) {
                return format!("tsum({t})");
            }
            let i = self.index(s, &t);
            return format!("{t}[{i}].q.n");
        }
        if self.rng.chance(6) {
            let n = if !s.ints.is_empty() && self.rng.chance(70) {
                self.rng.pick(&s.ints).to_string()
            } else {
                format!("{}", self.rng.below(19) as i64 - 6)
            };
            return format!("guard({n}, {})", self.rng.below(50));
        }
        match self.rng.below(10) {
            0..=3 if !s.ints.is_empty() => self.rng.pick(&s.ints).to_string(),
            4..=5 if !s.arrays.is_empty() => {
                let a = self.rng.pick(&s.arrays).to_string();
                let i = self.index(s, &a);
                format!("{a}[{i}]")
            }
            6 if !s.arrays.is_empty() => format!("len({})", self.rng.pick(&s.arrays)),
            7 if self.danger && self.rng.chance(15) => "4611686018427387904".to_string(),
            _ => format!("{}", self.rng.below(19) as i64 - 6),
        }
    }

    fn index(&mut self, s: &Scope, array: &str) -> String {
        if self.danger && self.rng.chance(7) {
            return format!("{}", self.rng.below(8));
        }
        let base = if s.ints.is_empty() {
            format!("{}", self.rng.below(100))
        } else {
            self.rng.pick(&s.ints).to_string()
        };
        format!("({base} % len({array}) + len({array})) % len({array})")
    }

    fn expr(&mut self, s: &Scope, depth: u32) -> String {
        if depth == 0 || self.rng.chance(35) {
            return self.atom(s);
        }
        let a = self.expr(s, depth - 1);
        let b = self.expr(s, depth - 1);
        match self.rng.below(9) {
            0 => format!("({a} + {b})"),
            1 => format!("({a} - {b})"),
            2 if self.danger && self.rng.chance(30) => format!("({a} * {b})"),
            2 => format!("(({a}) % 1000 * (({b}) % 1000))"),
            3 | 4 if self.danger && self.rng.chance(8) => format!("({a} / ({b}))"),
            3 => format!("({a} / (({b}) % 7 + 8))"),
            4 => format!("({a} % (({b}) % 7 + 8))"),
            5 if self.leaves > 0 => format!("l{}({a}, {b})", self.rng.below(self.leaves)),
            6 => format!("to_i64(to_f64({a}) * 0.5 + to_f64(({b}) % 100) / 3.0)"),
            7 => format!("-(({a}) % 1000)"),
            _ => format!("({a} + {b})"),
        }
    }

    fn cond(&mut self, s: &Scope, depth: u32) -> String {
        if depth > 0 && self.rng.chance(30) {
            let a = self.cond(s, depth - 1);
            let b = self.cond(s, depth - 1);
            return match self.rng.below(3) {
                0 => format!("({a}) and ({b})"),
                1 => format!("({a}) or ({b})"),
                _ => format!("not ({a})"),
            };
        }
        let op = ["==", "!=", "<", "<=", ">", ">="][self.rng.below(6) as usize];
        format!("{} {op} {}", self.expr(s, 1), self.expr(s, 1))
    }

    fn stmts(&mut self, s: &mut Scope, n: u64, at: At) {
        for _ in 0..n {
            if self.stmt(s, at) {
                break;
            }
        }
    }

    fn block(&mut self, s: &Scope, at: At) {
        let mut inner = s.clone();
        let n = 1 + self.rng.below(3);
        let at = At {
            depth: at.depth + 1,
            ..at
        };
        self.stmts(&mut inner, n, at);
    }

    /// Ritorna `true` dopo un salto: il resto del blocco sarebbe irraggiungibile.
    fn stmt(&mut self, s: &mut Scope, at: At) -> bool {
        let deeper = at.depth < 3;
        // Con numeri casuali a parte: il resto del programma non cambia.
        if !at.in_par && self.mut_rng.chance(14) {
            std::mem::swap(&mut self.rng, &mut self.mut_rng);
            self.mut_stmt(s);
            std::mem::swap(&mut self.rng, &mut self.mut_rng);
        }
        if !at.in_par && self.enum_rng.chance(12) {
            std::mem::swap(&mut self.rng, &mut self.enum_rng);
            self.enum_stmt(s);
            std::mem::swap(&mut self.rng, &mut self.enum_rng);
        }
        if !at.in_par && self.lib_rng.chance(10) {
            std::mem::swap(&mut self.rng, &mut self.lib_rng);
            self.lib_stmt(s);
            std::mem::swap(&mut self.rng, &mut self.lib_rng);
        }
        if self.rng.chance(12) {
            self.speed_stmt(s, at);
            return false;
        }
        if self.rng.chance(16) {
            self.short_stmt(s, at);
            return false;
        }
        if self.rng.chance(22) {
            self.nested_stmt(s, at);
            return false;
        }
        if self.rng.chance(30) {
            self.data_stmt(s);
            return false;
        }
        if self.rng.chance(30) {
            self.text_stmt(s);
            return false;
        }
        match self.rng.below(16) {
            0 | 1 => {
                let e = self.expr(s, 3);
                let n = self.name("v");
                self.line(format!("var {n} = ({e}) % 100000"));
                s.ints.push(n.clone());
                s.vars.push(n);
            }
            2 if !s.vars.is_empty() => {
                let v = self.rng.pick(&s.vars).to_string();
                let e = self.expr(s, 3);
                if self.danger && self.rng.chance(10) {
                    self.line(format!("{v} = {e}"));
                } else {
                    self.line(format!("{v} = ({e}) % 100000"));
                }
            }
            3 => {
                let n = self.name("a");
                let len = 1 + self.rng.below(5);
                if !s.arrays.is_empty() && self.rng.chance(30) {
                    let other = self.rng.pick(&s.arrays).to_string();
                    self.line(format!("var {n} = copy({other})"));
                } else if self.rng.chance(30) {
                    self.line(format!("var {n} = mk({len})"));
                } else {
                    let e = self.expr(s, 1);
                    self.line(format!("var {n} = array({len}, {e})"));
                }
                s.arrays.push(n.clone());
                s.writable.push(n.clone());
                s.owned.push(n);
            }
            4 | 5 if !s.writable.is_empty() => {
                let a = self.rng.pick(&s.writable).to_string();
                let i = self.index(s, &a);
                let e = self.expr(s, 2);
                self.line(format!("{a}[{i}] = ({e}) % 100000"));
            }
            6 if deeper => {
                let c = self.cond(s, 2);
                self.line(format!("if {c} {{"));
                self.block(s, at);
                if self.rng.chance(50) {
                    self.line("} else {");
                    self.block(s, at);
                }
                self.line("}");
            }
            7 if deeper => {
                let i = self.name("ix");
                let k = self.rng.below(4);
                self.line(format!("for {i} in 0..{k} {{"));
                let mut inner = s.clone();
                inner.ints.push(i);
                self.block(
                    &inner,
                    At {
                        in_loop: true,
                        ..at
                    },
                );
                self.line("}");
            }
            8 if deeper => {
                let w = self.name("w");
                self.line(format!("var {w} = 0"));
                self.line(format!("while {w} < 3 {{"));
                self.line(format!("{w} = {w} + 1"));
                let mut inner = s.clone();
                inner.ints.push(w);
                self.block(
                    &inner,
                    At {
                        in_loop: true,
                        ..at
                    },
                );
                self.line("}");
            }
            9 if at.in_loop => {
                let c = self.cond(s, 1);
                self.line(format!("if {c} {{"));
                let word = if self.rng.chance(50) && !at.in_par {
                    "break"
                } else {
                    "continue"
                };
                self.line(word);
                self.line("}");
            }
            10 if !at.in_par && self.rng.chance(40) => {
                let c = self.cond(s, 1);
                self.line(format!("if {c} {{"));
                let r = self.ret(s, at.ret);
                self.line(r);
                self.line("}");
            }
            11 if !at.in_par && at.ret == Ret::Void => {
                let e = self.expr(s, 2);
                self.line(format!("print({e})"));
            }
            12 if !at.in_loop && self.funcs > 0 && !s.arrays.is_empty() => {
                // Chiamata a una funzione precedente, con prestito esclusivo.
                if s.writable.is_empty() {
                    return false;
                }
                let y = self.rng.pick(&s.writable).to_string();
                let others: Vec<String> = s.arrays.iter().filter(|a| **a != y).cloned().collect();
                if others.is_empty() {
                    return false;
                }
                let x = self.rng.pick(&others).to_string();
                let without = Scope {
                    arrays: s.arrays.iter().filter(|a| **a != y).cloned().collect(),
                    ..s.clone()
                };
                let e = self.expr(&without, 2);
                let f = self.rng.below(self.funcs);
                let n = self.name("r");
                self.line(format!("let {n} = f{f}({e}, {x}, mut {y})"));
                s.ints.push(n);
            }
            13 if !s.owned.is_empty() && self.rng.chance(50) => {
                let a = self.rng.pick(&s.owned).to_string();
                let e = self.expr(s, 1);
                self.line(format!("{a} = array(1 + len({a}) % 4, {e})"));
            }
            14 => {
                let e = self.expr(s, 1);
                let n = self.name("v");
                let k = self.rng.below(6);
                self.line(format!("let {n} = rec({k}, ({e}) % 100)"));
                s.ints.push(n);
            }
            _ => {
                let e = self.expr(s, 2);
                let n = self.name("v");
                self.line(format!("let {n} = ({e}) % 100000"));
                s.ints.push(n);
            }
        }
        false
    }

    /// Indice di riga e di colonna, calcolati prima: chi modifica la griglia la
    /// nomina una volta sola.
    fn cell(&mut self, s: &Scope, grid: &str) -> (String, String) {
        let i = self.name("i");
        let j = self.name("j");
        let row = self.index(s, grid);
        self.line(format!("let {i} = {row}"));
        let base = if s.ints.is_empty() {
            self.rng.below(100).to_string()
        } else {
            self.rng.pick(&s.ints).to_string()
        };
        self.line(format!(
            "let {j} = ({base} % len({grid}[{i}]) + len({grid}[{i}])) % len({grid}[{i}])"
        ));
        (i, j)
    }

    fn new_grid(&mut self, s: &mut Scope) {
        let g = self.name("gd");
        let e = self.expr(s, 1);
        if self.rng.chance(50) {
            let n = 1 + self.rng.below(4);
            self.line(format!("var {g} = array({n}, mkrow({e}))"));
        } else {
            self.line(format!("var {g} = [mkrow({e}), [1, 2], mkrow(5)]"));
        }
        s.grids.push(g);
    }

    fn new_tree(&mut self, s: &mut Scope) {
        let t = self.name("tr");
        let e = self.expr(s, 1);
        let z = self.text(s, 1);
        self.line(format!(
            "var {t} = B(vals: mkrow({e}), name: cut({z}), kids: [])"
        ));
        s.trees.push(t);
    }

    /// Contenitori annidati: righe che crescono, prestiti, copie, cessioni,
    /// struct con array, `par for` sulle righe.
    fn nested_stmt(&mut self, s: &mut Scope, at: At) {
        // Quasi ogni forma ha bisogno di una griglia o di un albero.
        if s.grids.is_empty() {
            self.new_grid(s);
        }
        if s.trees.is_empty() {
            self.new_tree(s);
        }
        match self.rng.below(13) {
            0 => self.new_grid(s),
            1 => self.new_tree(s),
            // Una riga in più: nuova, o costruita in una variabile e poi ceduta.
            2 if !s.grids.is_empty() => {
                let g = self.rng.pick(&s.grids).to_string();
                let e = self.expr(s, 2);
                match self.rng.below(4) {
                    0 => self.line(format!("push(mut {g}, [({e}) % 100000, 1])")),
                    1 => self.line(format!("push(mut {g}, mkrow({e}))")),
                    2 => {
                        let r = self.name("rw");
                        self.line(format!("var {r} = mkrow({e})"));
                        self.line(format!("push(mut {r}, 3)"));
                        self.line(format!("push(mut {g}, {r})"));
                    }
                    _ => {
                        let c = self.name("rw");
                        self.line(format!("let {c} = copy({g}[0])"));
                        self.line(format!("push(mut {g}, {c})"));
                    }
                }
            }
            3 if !s.grids.is_empty() => {
                let g = self.rng.pick(&s.grids).to_string();
                let e = self.expr(s, 2);
                let (i, j) = self.cell(s, &g);
                match self.rng.below(5) {
                    0 => self.line(format!("{g}[{i}][{j}] = ({e}) % 100000")),
                    1 => self.line(format!("{g}[{i}][{j}] += ({e}) % 100")),
                    2 => self.line(format!("push(mut {g}[{i}], ({e}) % 100000)")),
                    3 => {
                        let v = self.name("v");
                        self.line(format!("var {v} = 0"));
                        self.line(format!(
                            "if len({g}[{i}]) > 1 {{\n{v} = 1 + pop(mut {g}[{i}])\n}}"
                        ));
                        s.ints.push(v);
                    }
                    // `pop` scartato di una riga intera.
                    _ => self.line(format!(
                        "if len({g}) > 1 and {i} + {j} >= 0 {{\npop(mut {g})\n}}"
                    )),
                }
            }
            // Un prestito, usato subito.
            4 if !s.grids.is_empty() => {
                let g = self.rng.pick(&s.grids).to_string();
                let i = self.index(s, &g);
                let r = self.name("bw");
                let v = self.name("v");
                self.line(format!("let {r} = {g}[{i}]"));
                if self.rng.chance(50) {
                    self.line(format!("var {v} = gsum({g}) % 1000"));
                    let x = self.name("e");
                    self.line(format!("for {x} in {r} {{\n{v} = ({v} + {x}) % 100000\n}}"));
                } else {
                    let again = self.name("bw");
                    self.line(format!("let {again} = {r}"));
                    self.line(format!(
                        "let {v} = {again}[0] + len({r}) + gsum({g}) % 1000"
                    ));
                }
                s.ints.push(v);
            }
            // La copia è indipendente.
            5 if !s.grids.is_empty() => {
                let g = self.rng.pick(&s.grids).to_string();
                let c = self.name("cp");
                let v = self.name("v");
                self.line(format!("var {c} = copy({g})"));
                self.line(format!("{c}[0][0] += 7"));
                self.line(format!("push(mut {c}, [1])"));
                self.line(format!("let {v} = gsum({c}) - gsum({g})"));
                s.ints.push(v);
            }
            // Cedere e riassegnare nello stesso blocco; `gset` con `mut`.
            6 if !s.grids.is_empty() => {
                let g = self.rng.pick(&s.grids).to_string();
                let e = self.expr(s, 1);
                if self.rng.chance(50) {
                    let t = self.name("tm");
                    self.line(format!("let {t} = {g}"));
                    self.line(format!("{g} = [mkrow({e}), copy({t}[0])]"));
                    let v = self.name("v");
                    self.line(format!("let {v} = gsum({t}) - gsum({g})"));
                    s.ints.push(v);
                } else {
                    self.line(format!("gset(mut {g}, {e})"));
                }
            }
            7 if !s.grids.is_empty() => {
                let g = self.rng.pick(&s.grids).to_string();
                let i = self.name("i");
                let at_i = self.index(s, &g);
                self.line(format!("let {i} = {at_i}"));
                match self.rng.below(3) {
                    0 => self.line(format!("swap(mut {g}, 0, {i})")),
                    1 => self.line(format!("sort(mut {g}[{i}])")),
                    _ => self.line(format!("{g}[{i}] = copy({g}[0])")),
                }
            }
            // `for` sulle righe, con un corpo qualsiasi che non tocca la griglia.
            8 if !s.grids.is_empty() && at.depth < 3 => {
                let g = self.rng.pick(&s.grids).to_string();
                let r = self.name("e");
                let v = self.name("v");
                let mut inner = s.without(&g);
                self.line(format!("var {v} = 0"));
                self.line(format!("for {r} in {g} {{"));
                self.line(format!("{v} = ({v} + {r}[len({r}) - 1]) % 100000"));
                inner.ints.push(v.clone());
                self.block(
                    &inner,
                    At {
                        in_loop: true,
                        ..at
                    },
                );
                self.line("}");
                s.ints.push(v);
            }
            9 if !s.trees.is_empty() => {
                let t = self.rng.pick(&s.trees).to_string();
                let e = self.expr(s, 2);
                match self.rng.below(6) {
                    0 => self.line(format!(
                        "push(mut {t}.kids, B(vals: mkrow({e}), name: \"figlio\", kids: []))"
                    )),
                    1 => self.line(format!("push(mut {t}.vals, ({e}) % 100000)")),
                    2 => self.line(format!("{t}.vals = mkrow({e})")),
                    3 => {
                        let k = self.name("i");
                        self.line(format!("let {k} = len({t}.kids) - 1"));
                        self.line(format!(
                            "if {k} >= 0 {{\npush(mut {t}.kids[{k}].vals, ({e}) % 100000)\n{t}.kids[{k}].name = {t}.name\n}}"
                        ));
                    }
                    // L'albero di prima diventa un figlio.
                    4 => {
                        let old = self.name("tm");
                        self.line(format!("if len({t}.kids) < 3 {{\nlet {old} = {t}"));
                        self.line(format!(
                            "{t} = B(vals: [({e}) % 100], name: \"sopra\", kids: [{old}])\n}}"
                        ));
                    }
                    _ => {
                        let c = self.name("cp");
                        let v = self.name("v");
                        self.line(format!("var {c} = array(2, copy({t}))"));
                        self.line(format!("push(mut {c}[0].vals, 9)"));
                        self.line(format!("{c}[0].name = \"cambiato davvero\""));
                        self.line(format!("let {v} = bsum({c}[0]) - bsum({c}[1]) + bsum({t})"));
                        s.ints.push(v);
                    }
                }
            }
            10 if !s.grids.is_empty() && !at.in_par && at.depth < 2 => {
                let g = self.rng.pick(&s.grids).to_string();
                let n = self.name("n");
                let p = self.name("p");
                let part = self.name("row");
                self.line(format!("let {n} = len({g})"));
                self.line(format!(
                    "par for {p} in 0..{n}, {part} in mut {g} by 1 {{\npush(mut {part}[0], {p})\n{part}[0][0] += len({part}[0])\nlet own = copy({part}[0])\n{part}[0][0] += own[len(own) - 1]\n}}"
                ));
            }
            // Cedere e uscire con `break`, che a volte non scatta mai.
            11 => {
                let buf = self.name("bk");
                let res = self.name("bk");
                let k = self.name("ix");
                let v = self.name("v");
                let e = self.expr(s, 1);
                let (turns, stop) = (self.rng.below(4), self.rng.below(5));
                self.line(format!("var {buf} = mkrow({e})"));
                self.line(format!("var {res} = [1]"));
                self.line(format!("for {k} in 0..{turns} {{"));
                self.line(format!("if {k} == {stop} {{\n{res} = {buf}\nbreak\n}}"));
                self.line(format!("{buf}[0] += 1\n}}"));
                self.line(format!("let {v} = len({res}) + {res}[0]"));
                s.ints.push(v);
            }
            _ if !s.grids.is_empty() => {
                let g = self.rng.pick(&s.grids).to_string();
                let v = self.name("v");
                self.line(format!("let {v} = gsum({g})"));
                s.ints.push(v);
            }
            _ => {}
        }
    }

    /// Le funzioni sui testi, `for i, x in` e il tipo scritto.
    fn lib_stmt(&mut self, s: &mut Scope) {
        let z = self.text(s, 1);
        let v = self.name("v");
        match self.rng.below(11) {
            8 => {
                let t = self.name("rt");
                let k = self.rng.below(40);
                self.line(format!(
                    "var {v} = 0\nif let {t} = rlit({k}) {{\n{v} = len({t}) + len({t}[1])\n}} else err {{\n{v} = len(err)\n}}"
                ));
            }
            9 => {
                let k = self.rng.below(40);
                self.line(format!("let {v} = rsum({k}) else -1"));
            }
            10 => {
                let a = self.name("ra");
                let k = self.rng.below(40);
                self.line(format!("var {a}: [str] = []"));
                self.line(format!("var {v} = 0"));
                self.line(format!(
                    "rput(mut {a}, {k}) else err {{\n{v} = len(err)\n}}"
                ));
                self.line(format!("rput(mut {a}, {k} + 1) else {{\n{v} += 1\n}}"));
                self.line(format!("{v} += len({a})"));
            }
            5 => {
                let (a, t) = (self.name("ma"), self.name("mt"));
                let k = self.rng.below(50);
                self.line(format!("let {a} = mkrow({k})"));
                self.line(format!("var {v} = oget({a}, {k} % 5) else 5"));
                self.line(format!(
                    "if let {t} = oitem({k}) {{\n{v} += len({t}[0])\n}} else {{\n{v} += 1\n}}"
                ));
                self.line(format!("if oget({a}, {v}) == none {{\n{v} += 2\n}}"));
            }
            6 => {
                let (h, t, n) = (self.name("mh"), self.name("mt"), self.name("mn"));
                let k = self.rng.below(50);
                self.line(format!("var {h} = Held(item: oitem({k}), n: none)"));
                self.line(format!("if {k} % 2 == 0 {{\n{h}.n = {k}\n}}"));
                self.line(format!("var {v} = {h}.n else 9"));
                self.line(format!(
                    "if let {t} = {h}.item {{\n{v} += len({t}[0])\n}}\n{h}.item = oitem({k} + 1)"
                ));
                self.line(format!(
                    "let {n} = copy({h}.item) else [\"manca\"]\n{v} += len({n}[0])"
                ));
            }
            7 => {
                let (l, o, t, n) = (
                    self.name("ml"),
                    self.name("mo"),
                    self.name("mt"),
                    self.name("mn"),
                );
                let k = self.rng.below(50);
                self.line(format!(
                    "let {l}: [[str]?] = [oitem({k}), none, oitem({k} + 1)]"
                ));
                self.line(format!(
                    "var {v} = 0\nfor {o} in {l} {{\nif let {t} = {o} {{\n{v} += len({t})\n}}\n}}"
                ));
                self.line(format!(
                    "var {n} = {k}\nwhile let {t} = oitem({n}) {{\n{v} += len({t}[0])\n{n} += 1\nif {n} > {k} + 3 {{\nbreak\n}}\n}}"
                ));
            }
            3 => {
                let (a, b) = (self.name("oa"), self.name("ob"));
                let k = self.rng.below(50);
                self.line(format!("var {a} = mkrow({k})"));
                self.line(format!("let {b} = own_push({a}, {k})"));
                self.line(format!("{a} = own_push(copy({b}), {k} + 1)"));
                self.line(format!(
                    "let {v} = len({a}) + len({b}) + own_text(fields(cut({z})), cut({z}), {k})"
                ));
            }
            0 => {
                let w = self.name("lw");
                self.line(format!("let {w}: [str] = fields(cut({z}) + \"  x\\ty \")"));
                self.line(format!(
                    "let {v} = len({w}) * 100 + len(join({w}, \",\")) % 100"
                ));
            }
            1 => {
                let w = self.name("lt");
                self.line(format!("let {w}: str = trim(\" \" + cut({z}) + \" \\r\")"));
                self.line(format!(
                    "var {v}: i64 = len({w})\nif starts_with({w}, \"a\") or ends_with({w}, {w}) {{\n{v} += 1\n}}\nif all_in({w}, \"a-z0-9 -\") {{\n{v} += 2\n}}"
                ));
            }
            2 => {
                let w = self.name("lx");
                let (i, x) = (self.name("li"), self.name("lc"));
                self.line(format!("let {w} = cut({z}) + \"a1 \""));
                self.line(format!(
                    "var {v} = 0\nfor {i}, {x} in {w} {{\nif all_in({x}, \"a-z\") {{\n{v} += {i}\n}} else if all_in({x}, \"0-9 \") {{\n{v} += len(chr({x}))\n}}\n}}"
                ));
            }
            _ => {
                let w = self.name("la");
                let (i, x) = (self.name("li"), self.name("lc"));
                let n = self.rng.below(9);
                self.line(format!("var {w}: [[i64]] = [[], [{n}0], []]"));
                self.line(format!(
                    "var {v} = 0\nfor {i}, {x} in {w} {{\n{v} += {i} + len({x})\n}}\n{v} += len(join({w}[1], \"+\"))"
                ));
            }
        }
        s.ints.push(v);
    }

    /// Istruzioni su `enum`, nelle forme ammesse.
    fn enum_stmt(&mut self, s: &mut Scope) {
        let e = self.expr(s, 1);
        let k = self.name("ek");
        self.line(format!("let {k} = ({e}) % 1000"));
        if s.shapes.is_empty() || self.rng.chance(15) {
            let x = self.name("es");
            self.line(format!("var {x} = mksh({k})"));
            s.shapes.push(x);
        }
        if s.shape_lists.is_empty() || self.rng.chance(10) {
            let l = self.name("el");
            self.line(format!(
                "var {l} = [mksh({k}), mksh({k} + 1), mksh({k} + 4)]"
            ));
            s.shape_lists.push(l);
        }
        let x = self.rng.pick(&s.shapes).to_string();
        let l = self.rng.pick(&s.shape_lists).to_string();
        let v = self.name("v");
        match self.rng.below(12) {
            0 => {
                self.line(format!("{x} = mksh({k} + 3)"));
                self.line(format!("let {v} = shsum({x})"));
            }
            1 => {
                self.line(format!("shset(mut {x}, {k})"));
                self.line(format!("let {v} = shsum({x})"));
            }
            2 => {
                self.line(format!("push(mut {l}, mksh({k}))"));
                self.line(format!("shset(mut {l}[len({l}) - 1], {k} + 1)"));
                self.line(format!("let {v} = len({l}) + shsum({l}[len({l}) - 1])"));
            }
            // Un ciclo con prestiti dai rami, `break` e `continue`.
            3 => {
                let (t, it) = (self.name("et"), self.name("ex"));
                let (a, b, c) = (self.name("eb"), self.name("eb"), self.name("eb"));
                self.line(format!(
                    "var {t} = 0\nfor {it} in {l} {{\nmatch {it} {{\nbag({a}, _) => {t} = ({t} + {a}[0]) % 100000\ntxt({b}) => {{\n{t} += len({b})\n}}\nnum({c}) => {{\nif {c} > 500 {{\nbreak\n}}\n{t} += {c}\n}}\nelse => continue\n}}\n}}\nlet {v} = {t}"
                ));
            }
            // Un valore senza nome: i suoi nomi si cedono.
            4 => {
                let (t, a, b, c, d) = (
                    self.name("et"),
                    self.name("eb"),
                    self.name("eb"),
                    self.name("eb"),
                    self.name("eb"),
                );
                self.line(format!(
                    "var {t} = 0\nif len({l}) > 0 {{\nmatch pop(mut {l}) {{\nbag({a}, {b}) => {{\nvar {c} = {a}\npush(mut {c}, len({b}))\n{t} = {c}[0] + {c}[len({c}) - 1]\n}}\nnest(_, {d}) => {t} = len({d})\nelse => {t} = 3\n}}\n}}\nlet {v} = {t}"
                ));
            }
            // Il valore di un `match`, assegnato al valore esaminato.
            5 => {
                let (a, b, c, d) = (
                    self.name("eb"),
                    self.name("eb"),
                    self.name("eb"),
                    self.name("eb"),
                );
                self.line(format!(
                    "{x} = match {x} {{\nnum({a}) => Sh.txt(\"da num \" + to_str({a}))\nbag({b}, _) => Sh.num({b}[0])\ntxt({c}) => Sh.bag(mkrow(len({c})), {c})\nnest(_, {d}) => Sh.nest(Kind.k4, copy({d}))\nelse => mksh({k})\n}}"
                ));
                self.line(format!("let {v} = shsum({x})"));
            }
            // La radice cambia dopo l'ultimo uso del nome prestato.
            6 => {
                let (t, a, n) = (self.name("et"), self.name("eb"), self.name("en"));
                self.line(format!(
                    "var {t} = 0\nif len({l}) > 0 {{\nmatch {l}[0] {{\nbag({a}, _) => {{\nlet {n} = len({a}) + {a}[0]\npush(mut {l}, mksh({n}))\n{t} = {n}\n}}\nelse => {t} = 1\n}}\n}}\nlet {v} = {t}"
                ));
            }
            7 => {
                let (kk, i) = (self.name("ee"), self.name("ei"));
                self.line(format!(
                    "var {kk} = Kind.k0\nfor {i} in 0..({k} % 13 + 13) % 13 {{\n{kk} = kn({kk})\n}}\nvar {v} = kv({kk})\nif {kk} == Kind.k3 {{\n{v} += 100\n}}"
                ));
            }
            // Letterali di testo e interi, come valore.
            8 => {
                let z = self.text(s, 1);
                let (w, m) = (self.name("ew"), self.name("em"));
                self.line(format!("let {w} = cut({z})"));
                self.line(format!(
                    "let {m} = match {w} {{\n\"\" => 0\n\"ab\", \"a\" => 1\nelse => len({w})\n}}"
                ));
                self.line(format!(
                    "let {v} = match {m} {{\n0, 1 => 10\n2 => 20\n-3 => 30\nelse => {m} % 100\n}}"
                ));
            }
            // Raramente oltre la fine: T03 nel valore esaminato.
            9 if self.danger && self.rng.chance(20) => {
                let a = self.name("eb");
                self.line(format!(
                    "let {v} = match {l}[len({l})] {{\nnum({a}) => {a}\nelse => 0\n}}"
                ));
            }
            _ => self.line(format!("let {v} = shsum({x})")),
        }
        s.ints.push(v);
    }

    /// Chiamate con parametri `mut` di ogni tipo. Gli argomenti si calcolano
    /// prima: chi passa `mut` sta da solo nell'istruzione.
    fn mut_stmt(&mut self, s: &mut Scope) {
        let e = self.expr(s, 1);
        let k = self.name("mk");
        self.line(format!("let {k} = ({e}) % 1000"));
        let v = self.name("v");
        if s.muts.is_empty() || self.rng.chance(20) {
            let m = self.name("mm");
            let z = self.text(s, 1);
            self.line(format!(
                "var {m} = M(a: mkrow({k}), s: cut({z}), n: {k}, g: [[1], mkrow({k})], on: false, f: 1.5)"
            ));
            s.muts.push(m);
        }
        let m = self.rng.pick(&s.muts).to_string();
        match self.rng.below(13) {
            // Alias quasi vietati: la radice passata con `mut` si legge negli
            // indici del posto e negli argomenti scalari della stessa chiamata.
            9 | 10 => {
                let a = self.name("ma");
                self.line(format!("var {a} = mkrow({k})"));
                self.line(format!("push(mut {a}, len({a}))"));
                self.line(format!("swap(mut {a}, 0, len({a}) - 1)"));
                self.line(format!(
                    "push(mut {a}, ({a}[0] + {a}[len({a}) - 1]) % 100000)"
                ));
                self.line(format!("mn(mut {a}[len({a}) - 1], {a}[0])"));
                self.line(format!("mg(mut {a}, len({a}) + {a}[0] % 7)"));
                self.line(format!(
                    "mg(mut {m}.g[len({m}.g) - 1], len({m}.g) + {m}.n % 5)"
                ));
                self.line(format!("push(mut {m}.a, ({m}.n + len({m}.s)) % 100)"));
                self.line(format!("mn(mut {m}.n, len({m}.a) + {m}.n % 5)"));
                self.line(format!(
                    "let {v} = msum({m}) + len({a}) + {a}[0] % 100 + {a}[len({a}) - 1] % 100"
                ));
            }
            // Accodare sul posto a un campo e a un elemento, anche a sé stessi.
            11 => {
                let (ss, p) = (self.name("mf"), self.name("mc"));
                let z = self.text(s, 1);
                self.line(format!("var {ss} = [cut({z}), \"q\"]"));
                self.line(format!("let {p} = copy({ss})"));
                self.line(format!(
                    "if len({m}.s) < 40 {{\n{m}.s += {ss}[0]\n{m}.s = {m}.s + {m}.s\n}}"
                ));
                self.line(format!("{ss}[{k} % 2] += {ss}[0] + {ss}[1]"));
                self.line(format!("{ss}[1] = {ss}[1] + {ss}[1]"));
                self.line(format!(
                    "print(\"mc\", {ss}[0], {ss}[1], {p}[0], {p}[1], {m}.s)"
                ));
                self.line(format!("let {v} = len({ss}[0]) + len({ss}[1])"));
            }
            12 => {
                let x = self.name("mx");
                self.line(format!(
                    "var {x} = sqrt(to_f64(abs({k}))) - to_f64(max({k}, 3)) / 7.0"
                ));
                self.line(format!("{x} = min(abs({x}), max({x}, 0.0 / 0.0))"));
                self.line(format!("print({x}, max({x}, 2.5), min(0.0 / 0.0, {x}))"));
                self.line(format!("let {v} = min(max({k}, -5), 500) + abs({k} - 500)"));
            }
            0 => {
                let r = self.name("mr");
                self.line(format!("let {r} = mm(mut {m}, {k})"));
                self.line(format!("let {v} = {r} + msum({m})"));
            }
            1 => {
                let f = ["mr", "me", "mo"][self.rng.below(3) as usize];
                self.line(format!("{f}(mut {m}.a, {k} % 6)"));
                self.line(format!("let {v} = msum({m})"));
            }
            2 => {
                self.line(format!("ms(mut {m}.s, {k})"));
                self.line(format!("mn(mut {m}.n, {k})"));
                self.line(format!("mflip(mut {m}.on)"));
                self.line(format!("let {v} = msum({m})"));
            }
            // Un posto dietro un indice: si riscrive in memoria.
            3 => {
                let last = self.name("ml");
                self.line(format!("let {last} = len({m}.g) - 1"));
                self.line(format!("mg(mut {m}.g[{last}], {k})"));
                self.line(format!("mn(mut {m}.g[{last}][0], {k})"));
                self.line(format!("let {v} = msum({m})"));
            }
            // Più di quattro valori da restituire, con `return` anticipato.
            4 => {
                let (n, x, b, t, a) = (
                    self.name("mv"),
                    self.name("mv"),
                    self.name("mv"),
                    self.name("mv"),
                    self.name("mv"),
                );
                let z = self.text(s, 1);
                self.line(format!(
                    "var {n} = {k}\nvar {x} = 2.5\nvar {b} = false\nvar {t} = cut({z})\nvar {a} = mkrow({k})"
                ));
                self.line(format!(
                    "let {v} = mfive(mut {n}, mut {x}, mut {b}, mut {t}, mut {a}, {k})"
                ));
                self.line(format!(
                    "if {b} and len({t}) > 0 {{\nms(mut {t}, {n} + len({a}))\n}}"
                ));
                self.line(format!(
                    "print(\"mv\", {n}, \" \", {x}, \" \", {b}, \" \", {t}, \" \", len({a}), \" \", {a}[0])"
                ));
            }
            5 if !s.owned.is_empty() => {
                let a = self.rng.pick(&s.owned).to_string();
                let f = ["mg", "mr", "me"][self.rng.below(3) as usize];
                self.line(format!("{f}(mut {a}, {k} % 5 + 1)"));
                self.line(format!("let {v} = len({a})"));
            }
            // Un elemento `bool`, `f64` e `str` di un array.
            6 => {
                let (fl, fs, ss) = (self.name("mf"), self.name("mf"), self.name("mf"));
                let z = self.text(s, 1);
                self.line(format!("var {fl} = array(3, {k} % 2 == 0)"));
                self.line(format!("var {fs} = [1.0, 2.0]"));
                self.line(format!("var {ss} = [cut({z}), \"q\"]"));
                self.line(format!("mflip(mut {fl}[2])"));
                self.line(format!("mx(mut {fs}[1], mut {fl}[0], {k})"));
                self.line(format!("ms(mut {ss}[1], {k})"));
                self.line(format!(
                    "print(\"mf\", {fl}[0], \" \", {fl}[1], \" \", {fl}[2], \" \", {fs}[1], \" \", {ss}[1])"
                ));
                self.line(format!("let {v} = len({ss}[1])"));
            }
            // Gli elementi di un array di struct.
            7 => {
                let (t, c) = (self.name("mt"), self.name("mc"));
                self.line(format!("var {t} = [copy({m})]"));
                self.line(format!("let {c} = copy({m})"));
                self.line(format!("push(mut {t}, {c})"));
                let r = self.name("mr");
                self.line(format!("let {r} = mm(mut {t}[1], {k})"));
                self.line(format!("let {v} = {r} + msum({t}[0]) + msum({t}[1])"));
            }
            _ => self.line(format!("let {v} = msum({m})")),
        }
        s.ints.push(v);
    }

    /// Le forme brevi: array per elementi, `for x in`, `+=` e simili, `print`
    /// con più valori, `split`, `sort`, `swap`, `index_of`, `is_i64`, `is_f64`.
    fn short_stmt(&mut self, s: &mut Scope, at: At) {
        match self.rng.below(10) {
            0 => {
                let n = self.name("a");
                let items: Vec<String> = (0..1 + self.rng.below(4))
                    .map(|_| format!("({}) % 100000", self.expr(s, 1)))
                    .collect();
                self.line(format!("var {n} = [{}]", items.join(", ")));
                s.arrays.push(n.clone());
                s.writable.push(n.clone());
                s.owned.push(n);
            }
            1 => {
                let n = self.name("zl");
                let a = self.text(s, 1);
                let b = self.text(s, 1);
                self.line(format!("var {n} = [cut({a}), cut({b}), \"q\"]"));
                s.lists.push(n.clone());
                s.lists_owned.push(n);
            }
            // `for x in` su un array, anche nuovo; il corpo è qualsiasi.
            2 => {
                if at.depth >= 3 {
                    return;
                }
                let x = self.name("e");
                let mut inner = s.clone();
                let source = if !s.arrays.is_empty() && self.rng.chance(70) {
                    let a = self.rng.pick(&s.arrays).to_string();
                    inner.writable.retain(|w| *w != a);
                    inner.owned.retain(|w| *w != a);
                    a
                } else if self.rng.chance(50) {
                    let e = self.expr(s, 1);
                    format!("[({e}) % 1000, 2, 3]")
                } else {
                    let n = self.rng.below(5);
                    format!("mk({n})")
                };
                self.line(format!("for {x} in {source} {{"));
                inner.ints.push(x);
                self.block(
                    &inner,
                    At {
                        in_loop: true,
                        ..at
                    },
                );
                self.line("}");
            }
            // `for x in` su stringhe: i byte, o i pezzi di `split` e `fields`.
            3 => {
                let x = self.name("e");
                let c = self.name("v");
                let text = self.text(s, 2);
                self.line(format!("var {c} = 0"));
                if self.rng.chance(50) {
                    self.line(format!("for {x} in {text} {{"));
                    self.line(format!("if {x} == 'a' {{\ncontinue\n}}"));
                    self.line(format!("{c} += {x} - '0'"));
                } else {
                    // Il pezzo conservato oltre il giro, e testi oltre i 15 byte.
                    let kept = self.name("z");
                    let ix = self.name("li");
                    self.line(format!("var {kept} = \"\""));
                    let long = ["", " + \" a-piece-longer-than-fifteen-bytes a\""]
                        [self.rng.below(2) as usize];
                    let sep = ["a", " ", "-", "\\n", "bc"][self.rng.below(5) as usize];
                    let source = if self.rng.chance(35) {
                        format!("fields({text}{long})")
                    } else {
                        format!("split({text}{long}, \"{sep}\")")
                    };
                    self.line(format!("for {ix}, {x} in {source} {{"));
                    self.line(format!(
                        "if {ix} % 3 != 1 {{\n{kept} = {x}\n}}\n{c} += len({kept}) + {ix}"
                    ));
                    self.line(format!(
                        "{c} += len({x}) * 100 + (parse_i64({x}) else 7) % 1000"
                    ));
                    self.line(format!(
                        "if parse_i64({x}) != none or parse_f64({x}) != none {{\n{c} += 1\n}}"
                    ));
                    if !at.in_par && at.ret == Ret::Int && self.rng.chance(20) {
                        self.line(format!("if len({x}) > 4 {{\nreturn len({x})\n}}"));
                    } else if self.rng.chance(30) {
                        self.line(format!("if len({x}) > 4 {{\nbreak\n}}"));
                    }
                }
                self.line("}");
                // `let f = fields(..)`: solo `len` e `f[i]`, o con un uso che la
                // fa scappare.
                if self.rng.chance(40) {
                    let f = self.name("lf");
                    let more = [
                        "",
                        " + \" 1 2 3 4 5 6\"",
                        " + \" a-field-longer-than-fifteen-bytes\"",
                    ][self.rng.below(3) as usize];
                    self.line(format!("let {f} = fields({text}{more})"));
                    self.line(format!(
                        "for i{f} in 0..len({f}) {{\n{c} += len({f}[i{f}]) * 10 + (parse_i64({f}[i{f}]) else 3) % 100\n}}"
                    ));
                    self.line(format!(
                        "if len({f}) > 0 {{\n{c} += len({f}[len({f}) - 1])\n}}"
                    ));
                    if self.rng.chance(25) {
                        self.line(format!("{c} += len(join({f}, \",\"))"));
                    }
                }
                s.ints.push(c);
            }
            // Operatori composti su variabili, elementi e campi.
            4 | 5 => {
                let e = self.expr(s, 1);
                let op = ["+=", "-=", "%=", "/="][self.rng.below(4) as usize];
                let value = match op {
                    "+=" | "-=" => format!("({e}) % 1000"),
                    _ if self.danger && self.rng.chance(8) => format!("({e}) % 3"),
                    _ => format!("({e}) % 7 + 8"),
                };
                match self.rng.below(5) {
                    0 if !s.vars.is_empty() => {
                        let v = self.rng.pick(&s.vars).to_string();
                        self.line(format!("{v} {op} {value}"));
                    }
                    1 if !s.writable.is_empty() => {
                        let a = self.rng.pick(&s.writable).to_string();
                        let i = self.index(s, &a);
                        self.line(format!("{a}[{i}] {op} {value}"));
                    }
                    2 if !s.recs_var.is_empty() => {
                        let r = self.rng.pick(&s.recs_var).to_string();
                        let field = if self.rng.chance(50) { "m" } else { "q.p.a" };
                        self.line(format!("{r}.{field} {op} {value}"));
                        self.line(format!("{r}.{field} %= 1000"));
                    }
                    3 if !s.tables_owned.is_empty() => {
                        let t = self.rng.pick(&s.tables_owned).to_string();
                        let i = self.index(s, &t);
                        self.line(format!("{t}[{i}].q.n {op} {value}"));
                        self.line(format!("{t}[{i}].q.n %= 1000"));
                    }
                    _ if !s.strs.is_empty() => {
                        let z = self.rng.pick(&s.strs).to_string();
                        let a = self.text(s, 2);
                        self.line(format!("if len({z}) < 60 {{\n{z} += {a}\n}}"));
                        if !s.lists_owned.is_empty() {
                            let l = self.rng.pick(&s.lists_owned).to_string();
                            let i = self.index(s, &l);
                            self.line(format!("if len({l}[0]) < 60 {{\n{l}[{i}] += {z}\n}}"));
                        }
                    }
                    _ => {}
                }
            }
            6 if !at.in_par && at.ret == Ret::Void => {
                let a = self.expr(s, 2);
                let z = self.text(s, 2);
                let b = self.cond(s, 1);
                let v = self.name("v");
                self.line(format!("var {v} = false"));
                self.line(format!("if {b} {{\n{v} = true\n}}"));
                self.line(format!(
                    "print(\"m\", {a}, ' ', {z}, {v}, to_f64({a}) / 3.0)"
                ));
            }
            7 if !s.writable.is_empty() => {
                let a = self.rng.pick(&s.writable).to_string();
                if self.rng.chance(50) {
                    self.line(format!("sort(mut {a})"));
                } else {
                    let without = s.without(&a);
                    let i = if self.danger && self.rng.chance(5) {
                        "9".to_string()
                    } else {
                        "0".to_string()
                    };
                    let j = if without.ints.is_empty() {
                        "0".to_string()
                    } else {
                        let k = self.rng.pick(&without.ints).to_string();
                        format!("({k} % 97 + 97) % len({a})")
                    };
                    // `j` usa `len(a)`: si calcola prima, fuori dalla chiamata.
                    let n = self.name("v");
                    self.line(format!("let {n} = {j}"));
                    self.line(format!("swap(mut {a}, {i}, {n})"));
                }
            }
            8 if !s.lists_owned.is_empty() => {
                let l = self.rng.pick(&s.lists_owned).to_string();
                let c = self.name("v");
                if self.rng.chance(50) {
                    self.line(format!("sort(mut {l})"));
                } else {
                    let n = self.name("v");
                    self.line(format!("let {n} = len({l}) - 1"));
                    self.line(format!("swap(mut {l}, 0, {n})"));
                }
                let without = s.without(&l);
                let text = self.text(&without, 1);
                self.line(format!("let {c} = index_of({l}, {text}) else -1"));
                s.ints.push(c);
            }
            9 if !s.arrays.is_empty() => {
                let a = self.rng.pick(&s.arrays).to_string();
                let e = self.expr(s, 1);
                let c = self.name("v");
                self.line(format!("let {c} = index_of({a}, {e}) else -1"));
                s.ints.push(c);
            }
            _ => {}
        }
    }

    /// Le forme che il compilatore tratta a parte: scelte senza salti, resti per
    /// potenze di due, contatori, conteggio dei `true`, indici certi e fette accodate.
    fn speed_stmt(&mut self, s: &mut Scope, at: At) {
        match self.rng.below(7) {
            // Scelta fra lineari e divisioni, a volte al limite dell'overflow.
            0 | 1 => {
                let q = self.name("v");
                let start = if self.danger && self.rng.chance(12) {
                    format!("{}", 3_074_457_345_618_258_598u64 + self.rng.below(9))
                } else {
                    format!("({}) % 1000", self.expr(s, 1))
                };
                self.line(format!("var {q} = {start}"));
                let d = 1 << self.rng.below(4);
                let yes = match self.rng.below(3) {
                    0 => format!("{q} / {d}"),
                    1 => format!("{q} - {d}"),
                    _ => format!("{q} * 2 - {d}"),
                };
                let cond = match self.rng.below(3) {
                    0 => format!("{q} % {d} == 0"),
                    1 => format!("{q} % {d} != 0"),
                    _ => self.cond(s, 1),
                };
                self.line(format!("if {cond} {{\n{q} = {yes}"));
                if self.rng.chance(75) {
                    self.line(format!("}} else {{\n{q} = 3 * {q} + 1"));
                }
                self.line("}");
                // Il resto del programma lo vede ridotto.
                let v = self.name("v");
                self.line(format!("let {v} = {q} % 100000"));
                s.ints.push(v);
            }
            // Scelta fra `f64` e fra `bool`.
            2 => {
                let x = self.name("fz");
                let e = self.expr(s, 1);
                self.line(format!("var {x} = to_f64(({e}) % 1000) / 4.0"));
                let b = self.name("bz");
                self.line(format!("var {b} = false"));
                let c = self.cond(s, 1);
                self.line(format!(
                    "if {c} {{\n{x} = {x} * 0.5 + 1.0\n}} else {{\n{x} = {x} - 2.0\n}}"
                ));
                self.line(format!("if {c} {{\n{b} = true\n}}"));
                let v = self.name("v");
                self.line(format!("var {v} = to_i64({x})"));
                self.line(format!("if {b} {{\n{v} = {v} + 1000\n}}"));
                s.ints.push(v);
            }
            // Contatore con passi piccoli.
            3 => {
                let c = self.name("v");
                let k = self.name("ix");
                let n = self.rng.below(12);
                let step = self.rng.below(17);
                self.line(format!("var {c} = 5"));
                self.line(format!("for {k} in 0..{n} {{"));
                self.line(format!(
                    "if {k} % 2 == 0 {{\n{c} = {c} + {step}\n}} else {{\n{c} = {c} - 1\n}}"
                ));
                self.line("}");
                s.ints.push(c);
            }
            // Conteggio dei `true`, a volte fuori dai limiti.
            4 => {
                let flags = self.name("fl");
                let k = self.name("ix");
                let len = 1 + self.rng.below(600);
                let m = 1 + self.rng.below(5);
                self.line(format!("var {flags} = array({len}, false)"));
                self.line(format!(
                    "for {k} in 0..len({flags}) {{\n{flags}[{k}] = {k} % {m} == 0\n}}"
                ));
                let c = self.name("v");
                let lo = self.rng.below(3);
                let hi = if self.danger && self.rng.chance(6) {
                    len + 1
                } else {
                    len - self.rng.below(len.min(4))
                };
                let k = self.name("ix");
                self.line(format!("var {c} = 0"));
                self.line(format!(
                    "for {k} in {lo}..{hi} {{\nif {flags}[{k}] {{\n{c} = {c} + 1\n}}\n}}"
                ));
                s.ints.push(c);
            }
            // Indice certo, anche con `push` o `pop` nel corpo.
            5 if !s.arrays.is_empty() => {
                let a = self.rng.pick(&s.arrays).to_string();
                let c = self.name("v");
                let k = self.name("ix");
                let from = self.rng.below(2);
                self.line(format!("var {c} = 0"));
                self.line(format!("for {k} in {from}..len({a}) {{"));
                if s.owned.contains(&a) && !at.in_par {
                    if self.rng.chance(25) {
                        self.line(format!("if {k} == {from} {{\npush(mut {a}, {k})\n}}"));
                    } else if self.danger && self.rng.chance(8) {
                        let x = self.name("v");
                        self.line(format!("let {x} = pop(mut {a})"));
                    }
                }
                self.line(format!("{c} = ({c} + {a}[{k}] % 1000) % 100000"));
                self.line("}");
                s.ints.push(c);
            }
            // Fette accodate, anche di sé stessa, a cavallo dei 15 byte.
            _ => {
                if s.strs.is_empty() || self.rng.chance(40) {
                    let text = self.text(s, 2);
                    let z = self.name("z");
                    self.line(format!("var {z} = cut({text})"));
                    s.strs.push(z);
                }
                let z = self.rng.pick(&s.strs).to_string();
                let from = if self.rng.chance(40) {
                    z.clone()
                } else {
                    self.rng.pick(&s.strs).to_string()
                };
                let cut = if self.danger && self.rng.chance(5) {
                    "0, 30".to_string()
                } else if self.rng.chance(50) {
                    format!("0, (len({from}) + 1) / 2")
                } else {
                    format!("len({from}) / 2, len({from})")
                };
                self.line(format!(
                    "if len({z}) < 80 {{\n{z} = {z} + slice({from}, {cut})\n}}"
                ));
            }
        }
    }

    /// Struct, array di struct, `push` e `pop`.
    fn data_stmt(&mut self, s: &mut Scope) {
        match self.rng.below(12) {
            0 => {
                let e = self.expr(s, 2);
                let n = self.name("r");
                let value = match self.rng.below(3) {
                    0 => format!("mkr({e})"),
                    1 => format!("R(q: mkq({e}), m: ({e}) % 100)"),
                    _ if !s.recs.is_empty() => format!("bump({}, {e})", self.rng.pick(&s.recs)),
                    _ => format!("mkr({e})"),
                };
                self.line(format!("var {n} = {value}"));
                s.recs.push(n.clone());
                s.recs_var.push(n);
            }
            1 if !s.recs_var.is_empty() => {
                let r = self.rng.pick(&s.recs_var).to_string();
                let e = self.expr(s, 2);
                match self.rng.below(4) {
                    0 => self.line(format!("{r}.m = ({e}) % 1000")),
                    1 => self.line(format!("{r}.q.p.a = ({e}) % 1000")),
                    2 => self.line(format!("{r}.q = mkq({e})")),
                    _ => self.line(format!("{r} = bump({r}, {e})")),
                }
            }
            2 => {
                let e = self.expr(s, 1);
                let n = self.name("t");
                if self.rng.chance(50) {
                    let len = 1 + self.rng.below(4);
                    self.line(format!("var {n} = array({len}, mkr({e}))"));
                } else {
                    // Nasce vuoto e cresce più volte.
                    let len = 1 + self.rng.below(20);
                    let k = self.name("ix");
                    self.line(format!("var {n} = array(0, mkr({e}))"));
                    self.line(format!(
                        "for {k} in 0..{len} {{\npush(mut {n}, mkr({k} * 7))\n}}"
                    ));
                }
                s.tables.push(n.clone());
                s.tables_owned.push(n);
            }
            3 if !s.tables_owned.is_empty() => {
                let t = self.rng.pick(&s.tables_owned).to_string();
                let i = self.index(s, &t);
                let e = self.expr(s, 2);
                match self.rng.below(3) {
                    0 => self.line(format!("{t}[{i}] = mkr({e})")),
                    1 => self.line(format!("{t}[{i}].q.p.a = ({e}) % 1000")),
                    _ => self.line(format!("{t}[{i}].q = mkq({e})")),
                }
            }
            4 if !s.tables.is_empty() => {
                let t = self.rng.pick(&s.tables).to_string();
                let i = self.index(s, &t);
                let n = self.name("r");
                self.line(format!("var {n} = {t}[{i}]"));
                s.recs.push(n.clone());
                s.recs_var.push(n);
            }
            5 if !s.tables_owned.is_empty() => {
                let t = self.rng.pick(&s.tables_owned).to_string();
                // Il valore non può nominare l'array passato con `mut`.
                let without = s.without(&t);
                let e = self.expr(&without, 2);
                if self.rng.chance(50) {
                    self.line(format!("push(mut {t}, mkr({e}))"));
                } else {
                    self.line(format!("edit(mut {t}, {e})"));
                }
            }
            6 if !s.tables_owned.is_empty() => {
                let t = self.rng.pick(&s.tables_owned).to_string();
                let n = self.name("r");
                self.line(format!("var {n} = mkr(0)"));
                if self.danger && self.rng.chance(30) {
                    self.line(format!("{n} = pop(mut {t})"));
                } else {
                    self.line(format!("if len({t}) > 1 {{\n{n} = pop(mut {t})\n}}"));
                }
                s.recs.push(n.clone());
                s.recs_var.push(n);
            }
            7 => {
                let len = 1 + self.rng.below(20);
                let n = self.name("a");
                let k = self.name("ix");
                self.line(format!("var {n} = array(0, 1)"));
                self.line(format!(
                    "for {k} in 0..{len} {{\npush(mut {n}, {k} * 5 - 9)\n}}"
                ));
                s.arrays.push(n.clone());
                s.writable.push(n.clone());
                s.owned.push(n);
            }
            8 | 9 if !s.owned.is_empty() => {
                let a = self.rng.pick(&s.owned).to_string();
                let without = s.without(&a);
                let e = self.expr(&without, 2);
                self.line(format!("push(mut {a}, ({e}) % 100000)"));
            }
            10 if !s.owned.is_empty() => {
                let a = self.rng.pick(&s.owned).to_string();
                let n = self.name("v");
                self.line(format!("var {n} = 0"));
                if self.danger && self.rng.chance(30) {
                    self.line(format!("{n} = pop(mut {a})"));
                } else {
                    self.line(format!("if len({a}) > 1 {{\n{n} = pop(mut {a})\n}}"));
                }
                s.ints.push(n.clone());
                s.vars.push(n);
            }
            _ => {}
        }
    }

    fn ret(&mut self, s: &Scope, ret: Ret) -> String {
        match ret {
            Ret::Int => format!("return ({}) % 100000", self.expr(s, 2)),
            Ret::Void => "return".to_string(),
        }
    }

    /// Un `par for` su un array di struct nuovo, con parti lette, copiate e scritte.
    fn par_table(&mut self, s: &mut Scope) {
        let t = self.name("t");
        let n = self.rng.below(30);
        let by = 1 + self.rng.below(3);
        let e = self.expr(s, 1);
        self.line(format!("var {t} = array({}, mkr({e}))", n * by));
        let i = self.name("p");
        let row = self.name("row");
        self.line(format!(
            "par for {i} in 0..{n}, {row} in mut {t} by {by} {{"
        ));
        let mut inner = s.clone();
        inner.ints.push(i.clone());
        inner.tables.push(row.clone());
        let e = self.expr(&inner, 2);
        let own = self.name("t");
        self.line(format!("var {own} = copy({row})"));
        self.line(format!("push(mut {own}, bump({row}[0], {i}))"));
        self.line(format!(
            "{row}[len({row}) - 1] = bump({own}[len({own}) - 1], {e})"
        ));
        self.line(format!("{row}[0].q.n = (tsum({own}) + {i}) % 1000"));
        self.line("}");
        if n > 0 {
            s.tables.push(t.clone());
            s.tables_owned.push(t);
        }
    }

    /// Indice ammesso dal ciclo vettoriale e quanto sposta `j`.
    fn vector_index(&mut self) -> (String, u64) {
        let shift = self.rng.below(3);
        let index = match self.rng.below(5) {
            0 => return ("j".into(), 0),
            1 => format!("{shift} + j"),
            2 => format!("j + {shift}"),
            3 => format!("{shift} * 2 - {shift} + j"),
            _ => format!("({shift} + 1) - 1 + j"),
        };
        (index, shift)
    }

    fn vector_expr(&mut self, reads: &[String], depth: u32) -> String {
        if depth == 0 || self.rng.chance(35) {
            return match self.rng.below(4) {
                0 => ["0.5", "3.0", "-0.0", "k"][self.rng.below(4) as usize].to_string(),
                _ => self.rng.pick(reads).to_string(),
            };
        }
        let a = self.vector_expr(reads, depth - 1);
        let b = self.vector_expr(reads, depth - 1);
        match self.rng.below(5) {
            0 => format!("({a} + {b})"),
            1 => format!("({a} - {b})"),
            2 => format!("{a} * {b}"),
            3 => format!("{a} / ({b})"),
            _ => format!("-({a})"),
        }
    }

    /// Cicli che il compilatore vettorizza, a volte oltre i limiti dell'array;
    /// stampa ogni elemento.
    fn vector_block(&mut self) {
        let out = self.name("fa");
        let input = self.name("fb");
        let len = 4 + self.rng.below(20);
        let i = self.name("ix");
        self.line(format!("var {out} = array({len}, 0.25)"));
        self.line(format!("var {input} = array({len}, 0.0)"));
        self.line(format!(
            "for {i} in 0..{len} {{\n{input}[{i}] = to_f64({i}) / 7.0 - 1.0\n}}"
        ));
        let k = self.name("v");
        let v = self.rng.below(20);
        self.line(format!("let {k} = to_f64({v}) / 3.0"));
        for _ in 0..1 + self.rng.below(3) {
            let (index, shift) = self.vector_index();
            let (other, other_shift) = self.vector_index();
            // L'ultimo giro che resta dentro; di rado uno oltre.
            let mut hi = len - shift.max(other_shift);
            if self.danger && self.rng.chance(8) {
                hi = len - shift + 1;
            }
            let lo = self.rng.below(3).min(hi);
            let reads = [
                format!("{out}[{index}]"),
                format!("{input}[{other}]"),
                format!("{input}[{index}]"),
            ];
            let value = self.vector_expr(&reads, 3).replace('k', &k);
            self.line(format!(
                "for j in {lo}..{hi} {{\n{out}[{index}] = {value}\n}}"
            ));
        }
        if self.rng.chance(35) {
            let table = self.name("fa");
            let by = 3 + self.rng.below(8);
            self.line(format!("var {table} = array({}, 1.5)", 6 * by));
            let row = self.name("row");
            let p = self.name("p");
            self.line(format!(
                "par for {p} in 0..6, {row} in mut {table} by {by} {{\nfor j in 0..len({row}) {{\n{row}[j] = {row}[j] * {k} - 0.5\n}}\n}}"
            ));
            let i = self.name("ix");
            self.line(format!(
                "for {i} in 0..len({table}) {{\nprint({table}[{i}])\n}}"
            ));
        }
        let i = self.name("ix");
        self.line(format!("for {i} in 0..{len} {{\nprint({out}[{i}])\n}}"));
    }

    /// Le forme degli interventi di velocità: minimi e massimi riusati dalla
    /// condizione, catene `else if` su un intero, cicli con indici affini (a volte
    /// fuori di uno), stringhe lette byte per byte, vettori che leggono lo stesso
    /// array in un'altra zona.
    fn speed_block(&mut self) {
        let n = self.rng.below(14);
        let over = |g: &mut Gen| u64::from(g.danger && g.rng.chance(12));
        let va = self.name("va");
        self.line(format!("var {va} = mk({n})"));
        let (best, at, i) = (self.name("best"), self.name("at"), self.name("i"));
        let start = self.rng.below(20);
        self.line(format!("var {best} = {start}"));
        self.line(format!("var {at} = 0 - 1"));
        let op = ["<", ">", "<=", ">=", "==", "!="][self.rng.below(6) as usize];
        let d = over(self);
        let lo = self.rng.below(3);
        let plus = self.rng.below(3);
        let e = if plus == 0 {
            format!("{va}[{i}]")
        } else {
            format!("{va}[{i}] + {plus}")
        };
        self.line(format!(
            "for {i} in {lo}..{n} + {d} {{\nif {e} {op} {best} {{\n{best} = {e}\n{at} = {i}\n}}\nif {best} {op} {at} {{\n{at} = {best}\n}} else {{\n{at} = {i}\n}}\n}}"
        ));
        self.line(format!("print({best}, \" \", {at})"));

        let (t, k, sel) = (self.name("t"), self.name("k"), self.name("sel"));
        let m = 1 + self.rng.below(9);
        let off = self.rng.below(3);
        let arms = 3 + self.rng.below(5);
        let mut chain = String::new();
        for a in 0..arms {
            let value = if self.rng.chance(10) { a / 2 } else { a };
            let body = match self.rng.below(5) {
                0 => "continue".to_string(),
                1 => format!("{sel} = {sel} + 1\n{t} += {sel}"),
                2 => format!("{t} += {a} * {k}"),
                3 if self.rng.chance(30) => "break".to_string(),
                _ => format!("{t} -= {a}"),
            };
            let word = if a == 0 { "if" } else { "} else if" };
            let _ = writeln!(chain, "{word} {sel} == {value} {{\n{body}");
        }
        if self.rng.chance(60) {
            let _ = writeln!(chain, "}} else {{\n{t} += 1");
        }
        chain.push('}');
        self.line(format!("var {t} = 0"));
        let turns = 10 + self.rng.below(30);
        self.line(format!(
            "for {k} in 0..{turns} {{\nvar {sel} = {k} % {m} + {off}\n{chain}\n}}"
        ));
        self.line(format!("print({t})"));

        // Indici affini nella variabile del ciclo, a volte uno oltre il limite.
        let (j, s) = (self.name("j"), self.name("s"));
        let count = self.rng.below(n + 1);
        let shift = self.rng.below(n + 1 - count);
        let d = over(self);
        let index = match self.rng.below(4) {
            0 => format!("{j} + {}", shift + d),
            1 => format!("{} - {j}", (count + shift + d).saturating_sub(1)),
            2 => format!("{j} * 1 + {shift} - {d}"),
            _ => format!("len({va}) - {count} - {shift} + {shift} + {j} + {d}"),
        };
        self.line(format!("var {s} = 0"));
        self.line(format!(
            "for {j} in 0..{count} {{\n{va}[{index}] = {va}[{index}] + 1\n{s} += {va}[{index}] * 3 + {va}[{index}] - ({j} - 1)\n}}"
        ));
        self.line(format!("print({s})"));

        // Lettura condizionata: si anticipa solo se l'indice è provato.
        let (x, p) = (self.name("px"), self.name("p"));
        let count = self.rng.below(n + 1);
        let d = over(self);
        let limit = self.rng.below(20);
        self.line(format!("var {x} = 0"));
        self.line(format!(
            "for {p} in 0..{count} {{\nif {va}[{p}] % 5 < {limit} % 5 {{\n{x} = {va}[{p} + {d}]\n}}\n{x} += 1\n}}"
        ));
        self.line(format!("print({x})"));

        let (z, h, c) = (self.name("sz"), self.name("h"), self.name("c"));
        let word = self.literal();
        let other = self.literal();
        self.line(format!("let {z} = {word} + {other}"));
        let d = over(self);
        self.line(format!("var {h} = 0"));
        self.line(format!(
            "for {c} in 0..len({z}) + {d} {{\n{h} = {h} * 7 % 100003 + {z}[{c}] + len({z})\n}}"
        ));
        self.line(format!("print({h})"));

        let (fa, q) = (self.name("fa"), self.name("q"));
        self.line(format!("var {fa} = array(32, 1.5)"));
        self.line(format!(
            "for {q} in 0..32 {{\n{fa}[{q}] = to_f64({q}) * 0.75\n}}"
        ));
        let count = self.rng.below(13);
        let w = self.rng.below(33 - count);
        let r = if self.rng.chance(35) {
            w
        } else if self.rng.chance(50) {
            (w + self.rng.below(5)).min(32 - count)
        } else {
            self.rng.below(33 - count)
        };
        let d = over(self);
        self.line(format!(
            "for {q} in 0..{count} {{\n{fa}[{w} + {q}] = {fa}[{w} + {q}] * 0.5 + {fa}[{r} + {d} + {q}]\n}}"
        ));
        self.line(format!("for {q} in 0..32 {{\nprint({fa}[{q}])\n}}"));

        // Con M7: indici calcolati in variabili nascoste, un indice che una
        // chiamata con `mut` cambia, un array che si accorcia nel corpo.
        let (ga, gc, gn) = (self.name("ga"), self.name("gc"), self.name("gn"));
        let n = 4 + self.rng.below(10);
        let count = self.rng.below(n + 1);
        let d = over(self);
        self.line(format!(
            "var {ga} = mk({n})\nvar {gc} = array(8, 0)\nvar {gn} = 0"
        ));
        let q = self.name("q");
        self.line(format!(
            "for {q} in 0..{count} + {d} {{\n{gc}[({ga}[{q}] % 8 + 8) % 8] += 1\n{ga}[({q} + {d}) / 2] += {ga}[{q}] % 100\n}}"
        ));
        let q = self.name("q");
        let grow = self.rng.below(3);
        self.line(format!(
            "for {q} in 0..{count} {{\n{ga}[{q} + {gn} % 3] += 1\n{gc}[{gn} % 8] += {ga}[{q}] % 10\nmn(mut {gn}, {q} * {grow})\n}}"
        ));
        let (q, t) = (self.name("q"), self.name("t"));
        // Di solito non si svuota; a volte sì, e la lettura va in trap.
        let least = 1 - over(self);
        self.line(format!(
            "var {t} = 0\nfor {q} in 0..len({ga}) / 2 {{\nif len({ga}) > {least} {{\n{t} += pop(mut {ga}) % 100\n}}\n{t} += {ga}[{q}] % 100\n}}"
        ));
        self.line(format!("print(\"g\", {t}, \" \", {gn}, \" \", len({ga}))"));
        let q = self.name("q");
        self.line(format!("for {q} in 0..8 {{\nprint({gc}[{q}])\n}}"));
    }

    /// Un `par for` che scrive stringhe, leggendo quelle esterne.
    fn par_text(&mut self, s: &mut Scope) {
        let l = self.name("zl");
        let n = self.rng.below(30);
        let by = 1 + self.rng.below(3);
        let e = self.text(s, 2);
        self.line(format!("var {l} = array({}, {e})", n * by));
        let i = self.name("p");
        let row = self.name("row");
        self.line(format!(
            "par for {i} in 0..{n}, {row} in mut {l} by {by} {{"
        ));
        let z = self.name("z");
        let outer = self.text(s, 2);
        self.line(format!("var {z} = cut({outer}) + to_str({i})"));
        self.line(format!("let own = copy({row})"));
        self.line(format!("if {i} % 3 == 0 {{\n{row}[0] = {z}\ncontinue\n}}"));
        self.line(format!("{z} = {z} + own[0] + {z}"));
        self.line(format!("{row}[len({row}) - 1] = cut({z})"));
        self.line("}");
        if n > 0 {
            s.lists.push(l.clone());
            s.lists_owned.push(l);
        }
    }

    /// Un `par for` su un array nuovo; nel corpo gli altri sono in sola lettura.
    fn par_for(&mut self, s: &mut Scope, at: At) {
        let c = self.name("c");
        let n = self.rng.below(40);
        let by = 1 + self.rng.below(4);
        let e = self.expr(s, 1);
        self.line(format!("var {c} = array({}, {e})", n * by));
        let i = self.name("p");
        let row = self.name("row");
        self.line(format!(
            "par for {i} in 0..{n}, {row} in mut {c} by {by} {{"
        ));
        let mut inner = Scope {
            ints: s.ints.clone(),
            vars: Vec::new(),
            arrays: s.arrays.clone(),
            writable: vec![row.clone()],
            recs: s.recs.clone(),
            tables: s.tables.clone(),
            lists: s.lists.clone(),
            named: s.named.clone(),
            named_tables: s.named_tables.clone(),
            // Nel corpo le stringhe esterne si leggono soltanto: non sono in `strs`,
            // che contiene quelle assegnabili.
            ..Scope::default()
        };
        inner.ints.push(i);
        inner.arrays.push(row.clone());
        let body = At {
            depth: at.depth + 1,
            in_loop: true,
            in_par: true,
            ..at
        };
        let count = 1 + self.rng.below(5);
        self.stmts(&mut inner, count, body);
        let v = self.expr(&inner, 2);
        let k = self.index(&inner, &row);
        self.line(format!("{row}[{k}] = ({v}) % 100000"));
        self.line("}");
        if n > 0 {
            s.arrays.push(c.clone());
            s.writable.push(c.clone());
            s.owned.push(c);
        }
    }
}

impl Scope {
    /// Lo stesso ambito senza un array, che sta per essere passato con `mut`.
    fn without(&self, name: &str) -> Scope {
        let mut s = self.clone();
        for list in [
            &mut s.arrays,
            &mut s.tables,
            &mut s.lists,
            &mut s.named_tables,
            &mut s.grids,
        ] {
            list.retain(|a| a != name);
        }
        s
    }
}

pub fn program(seed: u64) -> String {
    let mut g = Gen {
        rng: Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1),
        mut_rng: Rng(seed.wrapping_mul(0xC2B2_AE3D_27D4_EB4F) | 1),
        enum_rng: Rng(seed.wrapping_mul(0x27D4_EB2F_1656_67C5) | 1),
        lib_rng: Rng(seed.wrapping_mul(0x1F83_D9AB_FB41_BD6B) | 1),
        speed_rng: Rng(seed.wrapping_mul(0x1656_67B1_9E37_79F9) | 1),
        out: String::new(),
        names: 0,
        danger: seed.is_multiple_of(2),
        leaves: 0,
        funcs: 0,
    };
    g.line(STRUCTS);
    g.line(TEXT);
    g.line(NESTED);
    g.line(MUTS);
    g.line(SHAPES);
    g.line(OWNS);
    g.line(MAYBE);
    g.line(FALLIBLE);
    // Piccole funzioni, candidate all'inlining; ognuna può chiamare le precedenti.
    let leaves = 2 + g.rng.below(4);
    for k in 0..leaves {
        let s = Scope {
            ints: vec!["a".into(), "b".into()],
            ..Scope::default()
        };
        g.line(format!("fn l{k}(a: i64, b: i64) -> i64 {{"));
        if g.rng.chance(40) {
            let c = g.cond(&s, 1);
            let e = g.expr(&s, 1);
            g.line(format!("if {c} {{\nreturn ({e}) % 1000\n}}"));
        }
        let e = g.expr(&s, 2);
        g.line(format!("return ({e}) % 100000\n}}"));
        g.leaves = k + 1;
    }
    // Intervalli noti dei parametri: nei rami e dopo quelli che escono.
    g.line("fn guard(n: i64, m: i64) -> i64 {\nif n < 2 {\nreturn n % 1000 + 1\n}\nif n > 1000000 {\nreturn m % 7 + (n - 1000000) % 1000\n} else if n == 9 {\nreturn n * 3 - n * 2\n}\nreturn (3 * n + 1 + m % 100 - n * 2) % 100000\n}");
    g.line("fn mk(n: i64) -> [i64] {\nvar a = array(n, 1)\nfor i in 0..n {\na[i] = i * 3 - 2\n}\nreturn a\n}");
    g.line("fn rec(n: i64, a: i64) -> i64 {\nif n <= 0 {\nreturn a\n}\nlet t = array(2, a)\nreturn rec(n - 1, l0(t[1], n)) % 1000 + n\n}");
    // Una catena di funzioni con array in prestito e `mut`.
    let funcs = 1 + g.rng.below(5);
    for k in 0..funcs {
        g.line(format!("fn f{k}(a: i64, x: [i64], y: mut [i64]) -> i64 {{"));
        let mut s = Scope {
            ints: vec!["a".into()],
            vars: Vec::new(),
            arrays: vec!["x".into(), "y".into()],
            writable: vec!["y".into()],
            ..Scope::default()
        };
        let at = At {
            depth: 1,
            in_loop: false,
            in_par: false,
            ret: Ret::Int,
        };
        let n = 1 + g.rng.below(6);
        g.stmts(&mut s, n, at);
        if g.rng.chance(25) {
            g.par_for(&mut s, at);
        }
        let r = g.ret(&s, Ret::Int);
        g.line(r);
        g.line("}");
        g.funcs = k + 1;
    }
    g.line("fn main() {\nvar x = mk(4)\nvar y = array(3, 2)\nvar total = 0");
    // In testa, così un trap più avanti non impedisce di arrivarci.
    if g.rng.chance(55) {
        g.vector_block();
    }
    // Con numeri casuali a parte, come le chiamate con `mut`.
    if g.speed_rng.chance(70) {
        std::mem::swap(&mut g.rng, &mut g.speed_rng);
        g.speed_block();
        std::mem::swap(&mut g.rng, &mut g.speed_rng);
    }
    let mut s = Scope {
        ints: vec!["total".into()],
        vars: vec!["total".into()],
        arrays: vec!["x".into(), "y".into()],
        writable: vec!["x".into(), "y".into()],
        owned: vec!["x".into(), "y".into()],
        ..Scope::default()
    };
    let at = At {
        depth: 1,
        in_loop: false,
        in_par: false,
        ret: Ret::Void,
    };
    let n = 4 + g.rng.below(10);
    g.stmts(&mut s, n, at);
    for _ in 0..1 + g.rng.below(2) {
        g.par_for(&mut s, at);
    }
    if g.rng.chance(60) {
        g.par_table(&mut s);
    }
    if g.rng.chance(60) {
        g.par_text(&mut s);
    }
    for k in 0..funcs {
        g.line(format!("print(f{k}({k}, x, mut y))"));
    }
    for a in s.arrays.clone() {
        let sum = g.name("s");
        let i = g.name("ix");
        g.line(format!(
            "var {sum} = 0\nfor {i} in 0..len({a}) {{\n{sum} = {sum} + {a}[{i}] % 1000\n}}\nprint({sum})"
        ));
    }
    for v in s.ints.clone() {
        g.line(format!("print({v})"));
    }
    for r in s.recs.clone() {
        g.line(format!("print(rtot({r}))"));
    }
    for t in s.tables.clone() {
        g.line(format!("print(tsum({t}))"));
        g.line(format!("print(len({t}))"));
    }
    for z in s.strs.clone() {
        g.line(format!("print({z})"));
    }
    for l in s.lists.clone() {
        g.line(format!("print(joined({l}))"));
    }
    for u in s.named.clone() {
        g.line(format!("print({u}.name + {u}.tag)"));
    }
    for t in s.named_tables.clone() {
        g.line(format!("print({t}[len({t}) - 1].name)"));
    }
    for t in s.grids.clone() {
        g.line(format!("print(gsum({t}))"));
    }
    for t in s.trees.clone() {
        g.line(format!("print(bsum({t}))"));
    }
    for m in s.muts.clone() {
        g.line(format!("print(msum({m}), {m}.s)"));
    }
    for x in s.shapes.clone() {
        g.line(format!("print(shsum({x}))"));
    }
    for l in s.shape_lists.clone() {
        let (t, x) = (g.name("et"), g.name("ex"));
        g.line(format!(
            "var {t} = 0\nfor {x} in {l} {{\n{t} = ({t} * 7 + shsum({x})) % 100000\n}}\nprint({t})"
        ));
    }
    g.line("}");
    g.out
}
