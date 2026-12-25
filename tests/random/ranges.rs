//! Programmi casuali per gli intervalli di tutto il programma: contatori, resti,
//! contenuti di array, indici con somme, ricorsioni e parametri `mut`, con valori
//! intorno a dove un conto trabocca o un indice esce. Le variabili cambiano dopo i
//! confronti che le restringono: ciò che si sapeva deve sparire.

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

    fn of<T: Copy>(&mut self, v: &[T]) -> T {
        v[self.below(v.len() as u64) as usize]
    }
}

fn literal(v: i64) -> String {
    match v {
        i64::MIN => "(0 - 9223372036854775807 - 1)".into(),
        v if v < 0 => format!("(0 - {})", -v),
        v => v.to_string(),
    }
}

const PRIMES: [i64; 6] = [998_244_353, 1_000_000_007, 97, 10_007, 7, 4_294_967_291];

struct Gen {
    rng: Rng,
    out: String,
    /// Le variabili `i64` leggibili e quelle assegnabili.
    ints: Vec<String>,
    vars: Vec<String>,
    /// Quanti cicli sono aperti, e quanti nomi si sono usati.
    loops: u32,
    names: u32,
    /// I parametri di cui si sa il valore: lì un confronto può stare sul filo.
    exact: Vec<(&'static str, i64)>,
    /// Dentro una funzione ricorsiva: il suo nome.
    own: Option<String>,
}

impl Gen {
    fn edge(&mut self) -> i64 {
        let base = self.rng.of(&[
            0,
            1 << 31,
            1 << 32,
            1 << 48,
            1 << 61,
            1 << 62,
            i64::MAX - 2,
            i64::MIN + 2,
            998_244_353,
        ]);
        base + self.rng.of(&[-2, -1, 0, 1, 2])
    }

    fn value(&mut self) -> i64 {
        match self.rng.below(10) {
            0..=4 => self.rng.below(12) as i64,
            5 => -(self.rng.below(12) as i64),
            _ => self.edge(),
        }
    }

    fn atom(&mut self) -> String {
        match self.rng.below(12) {
            0..=6 => {
                let n = self.rng.below(self.ints.len() as u64) as usize;
                self.ints[n].clone()
            }
            7 => format!("a[{}]", self.rng.below(8)),
            8 => format!("b[{}]", self.rng.below(8)),
            9 => "len(a)".into(),
            _ => literal(self.rng.below(9) as i64),
        }
    }

    fn modulus(&mut self) -> i64 {
        if self.rng.chance(35) {
            1 << self.rng.of(&[1, 3, 10, 16, 31, 40])
        } else {
            self.rng.of(&PRIMES)
        }
    }

    fn expr(&mut self) -> String {
        let (x, y, z) = (self.atom(), self.atom(), self.atom());
        let m = self.modulus();
        match self.rng.below(24) {
            22 | 23 => {
                // Al più `2 * m`, e proprio lì quando `x` è grande.
                let m = m.min(1 << 61);
                let top = 2 * m + self.rng.of(&[-1, 0, 1]);
                format!("min(max({x}, 0), {top}) % {m}")
            }
            0 => format!("{x} + {y}"),
            1 => format!("{x} - {y}"),
            2 => format!("({x} + {y}) % {m}"),
            3 => format!("({x} % {m} + {y} % {m}) % {m}"),
            4 => format!("({x} % {m} - {y} % {m} + {m}) % {m}"),
            5 => format!("({x} % 998244353) * ({y} % 998244353) % {m}"),
            6 => format!("{x} / {m}"),
            7 => format!("{x} / ({y} + 1)"),
            8 => format!("{x} % ({y} - {z})"),
            9 => format!("0 - {x}"),
            10 => format!("-({x})"),
            11 => format!("abs({x}) - {y}"),
            12 => format!("min({x}, {y}) + max({y}, {z}) % {m}"),
            13 => format!("bit_and({x}, {y}) + {z}"),
            14 => format!("bit_xor(bit_or({x}, {y}), {z})"),
            15 => format!("shl({x}, {y} % 70)"),
            16 => format!("shr({x}, {y} % 64) + shl({z} % 256, 3)"),
            17 => format!("wrapping_mul({x}, {y}) / 2 + {z} % 5"),
            18 => format!("({x} * 31 + {y}) % {m}"),
            19 => format!("{x} * {}", self.rng.of(&[2i64, 3, 8, 1 << 31, 1 << 32])),
            20 => format!("bit_not({x}) % {m} + {y}"),
            _ => format!("{x} + {y} - {z} - 1"),
        }
    }

    /// Un'espressione che non cresce: così il programma va avanti.
    fn tame(&mut self) -> String {
        let m = self.modulus();
        let e = self.expr();
        match self.rng.below(4) {
            0 => format!("({e}) % {m}"),
            1 => format!("(({e}) % {m} + {m}) % {m}"),
            _ => self.atom(),
        }
    }

    fn some(&mut self) -> String {
        if self.rng.chance(20) {
            self.expr()
        } else {
            self.tame()
        }
    }

    fn cond(&mut self) -> String {
        let one = |g: &mut Gen| {
            let (x, y) = (g.atom(), g.atom());
            let op = g.rng.of(&["<", "<=", ">", ">=", "==", "!="]);
            match g.rng.below(6) {
                0 => format!("{x} {op} {}", literal(g.value())),
                1 => format!("{x} + {y} {op} {}", literal(g.value())),
                2 => format!("{x} - {y} {op} {}", g.atom()),
                3 => format!("{x} % 2 == 0"),
                4 => format!("{x} * 4 {op} {}", literal(g.value())),
                _ => format!("{x} {op} {y}"),
            }
        };
        let first = one(self);
        match self.rng.below(5) {
            0 => format!("{first} and {}", one(self)),
            1 => format!("{first} or {}", one(self)),
            2 => format!("not ({first} or {})", one(self)),
            _ => first,
        }
    }

    /// Un indice: di solito valido, a volte appena fuori o traboccante.
    fn index(&mut self) -> String {
        let (x, y) = (self.atom(), self.atom());
        match self.rng.below(44) {
            0..=3 | 14.. => format!("({x} % 8 + 8) % 8"),
            4 => format!("abs({x} % 4) + abs({y} % 4)"),
            5 => x,
            6 => format!("{x} + {y}"),
            7 => format!("{x} - {y} + {}", self.rng.below(4)),
            8 => format!("{x} + {y} - {x} % 3 - 1"),
            9 => format!("{} + {x}", literal(self.edge())),
            10 => format!("{x} - {}", self.rng.below(3)),
            12 => format!("{x} + {x} + {}", 2 + self.rng.below(8)),
            13 => format!("{x} + {y} + {z} + {}", self.rng.below(8), z = self.atom()),
            11 => format!("({x} % 2 + 1) * ({y} % 2 + 1) + 1"),
        }
    }

    fn line(&mut self, s: impl AsRef<str>) {
        self.out.push_str(s.as_ref());
        self.out.push('\n');
    }

    fn name(&mut self, prefix: &str) -> String {
        self.names += 1;
        format!("{prefix}{}", self.names)
    }

    fn array(&mut self) -> &'static str {
        self.rng.of(&["a", "b"])
    }

    fn var(&mut self) -> String {
        let n = self.rng.below(self.vars.len() as u64) as usize;
        self.vars[n].clone()
    }

    /// Un blocco fra graffe: ciò che vi nasce sparisce.
    fn block(&mut self, depth: u32) {
        let (ints, vars) = (self.ints.len(), self.vars.len());
        for _ in 0..1 + self.rng.below(3) {
            self.stmt(depth);
        }
        self.ints.truncate(ints);
        self.vars.truncate(vars);
    }

    /// Conti che non vanno in trap e che un intervallo sbagliato cambia: il segno,
    /// i 32 bit, il resto con una sottrazione.
    fn probe(&mut self, v: &str) {
        let m = self.modulus();
        self.line(format!(
            "print({v} % 8, {v} / 16, {v} % {m}, {v} / {m}, {v} % (abs({v} % 5) + 3))"
        ));
        if self.rng.chance(12) {
            let k = self.rng.of(&[2i64, 31, 1 << 20, 1 << 33]);
            self.line(format!("print({v} * {k} - 1)"));
        }
    }

    /// Un parametro di valore noto, un confronto sul filo e un conto che dopo quel
    /// confronto sta appena dentro o appena fuori.
    fn on_edge(&mut self) {
        if self.exact.is_empty() {
            return;
        }
        let (p, v) = self.rng.of(&self.exact.clone());
        let d = self.rng.of(&[0i64, 0, 0, 0, 1]);
        let (cond, risky) = if v >= 1 {
            let cond = match self.rng.below(3) {
                0 => format!("{p} <= {v}"),
                1 if v < i64::MAX => format!("{p} < {}", v + 1),
                _ => format!("not ({p} > {v})"),
            };
            (cond, format!("{p} + {}", literal(i64::MAX - v + d)))
        } else {
            let cond = match self.rng.below(3) {
                0 => format!("{p} >= {}", literal(v)),
                1 if v > i64::MIN => format!("{p} > {}", literal(v - 1)),
                _ => format!("not ({p} < {})", literal(v)),
            };
            // `v - MIN` non sta sempre in un `i64`: si toglie in due volte.
            let room = i128::from(v) - i128::from(i64::MIN) + i128::from(d);
            let half = (room / 2) as i64;
            let rest = (room - room / 2).min(i128::from(i64::MAX)) as i64;
            (cond, format!("{p} - {half} - {rest}"))
        };
        self.line(format!("if {cond} {{\nprint({risky})\n}}"));
    }

    /// Somme in un `for`, vicine a dove traboccano, anche in due cicli.
    fn sums(&mut self) {
        let (n, turns, step) = (
            self.name("k"),
            self.rng.below(6) as i64,
            self.rng.below(4) as i64,
        );
        let nested = self.rng.chance(40);
        let all = turns * step * if nested { 3 } else { 1 };
        let sign = self.rng.of(&[1i64, -1]);
        let from = sign * (i64::MAX - all + self.rng.of(&[-1i64, 0, 0, 0, 0, 1]).min(all));
        let x = self.atom();
        let what = match self.rng.below(3) {
            0 => step.to_string(),
            1 => format!("abs({x} % {})", step + 1),
            _ => format!("({n} % 1 + {step})"),
        };
        let op = if sign > 0 { "+" } else { "-" };
        self.line(format!(
            "var {n}s = {}\nfor {n} in 0..{turns} {{",
            literal(from)
        ));
        if nested {
            self.line(format!("for {n}j in 0..3 {{"));
        }
        self.line(format!("{n}s = {n}s {op} {what}"));
        if nested {
            self.line("}");
        }
        if self.rng.chance(20) {
            self.line(format!("if {n} == 3 {{\nbreak\n}}"));
        }
        self.line(format!("}}\nprint({n}s)"));
        // Dopo il ciclo, sul filo: `from` più tutti i passi, o un passo oltre.
        let last = i128::from(from) + i128::from(sign * all);
        let room = i128::from(i64::MAX) - last.abs() + i128::from(self.rng.chance(25));
        if let (0.., Ok(room)) = (room, i64::try_from(room)) {
            self.line(format!("print({n}s {op} {room})"));
        }
        self.probe(&format!("{n}s"));
    }

    /// Un ciclo che passa l'array con `mut` a chi forse lo accorcia o lo allunga.
    fn passing(&mut self) {
        let (a, n) = (self.array(), self.name("k"));
        let f = self.rng.of(&["keep", "shrink", "through", "keep"]);
        let (x, off) = (self.atom(), self.rng.below(3));
        let v = self.var();
        let end = self.rng.of(&["len(a)", "len(b)", "7", "6"]);
        self.line(format!("for {n} in 0..{end} {{"));
        self.line(format!("{v} = {v} % 1000 + {a}[{n}] % 1000"));
        self.line(format!("{f}(mut {a}, {n}, {x})"));
        self.line(format!("{a}[{n} + {off}] = {n}"));
        self.line("}");
    }

    /// Un ciclo con indici affini, che si provano prima di entrare: valgono in tutti
    /// i giri, o escono al primo, all'ultimo o in mezzo, o traboccano.
    fn grouped(&mut self) {
        let (n, a) = (self.name("k"), self.array());
        let (p, v) = if self.exact.is_empty() {
            (self.atom(), 0)
        } else {
            let (p, v) = self.rng.of(&self.exact.clone());
            (p.to_string(), v)
        };
        // `p - zero` vale poco: spesso zero.
        let zero = literal(v);
        let (lo, d) = (
            self.rng.below(3) as i64,
            self.rng.of(&[-1i64, 0, 0, 0, 0, 0, 0, 1]),
        );
        let hi = self.rng.of(&["8 - 2", "len(a) - 1", "7", "4", "len(b)"]);
        let index = match self.rng.below(14) {
            0 | 7.. => format!("{n} + {p} - {zero} + {}", literal(d)),
            1 => format!("{p} + {n} - {zero}"),
            2 => format!("{p} - {zero} + 7 - {n} + {}", literal(d)),
            3 => format!("{p} + {hi} - {n} - 1 - {zero}"),
            4 => format!("{n} * 2 + {p} - {zero} - 1"),
            5 => format!("{n} + {p} + {}", literal(d)),
            _ => format!("{n} + {} * ({p} - {zero})", 1i64 << 62),
        };
        let v = self.var();
        self.line(format!("for {n} in {}..{hi} {{", literal(lo - 1)));
        self.line(format!("if {n} >= {lo} {{"));
        match self.rng.below(3) {
            0 => self.line(format!("{a}[{index}] = {n} + {v} % 9")),
            1 => self.line(format!("{v} = {v} % 1000 + {a}[{index}] % 1000")),
            _ => self.line(format!(
                "if a[{n}] != 3 {{\n{v} = {v} % 7 + {a}[{index}] % 7\n}}"
            )),
        }
        self.line("}\n}");
    }

    /// `while` che contano, avanti e indietro, con un indice scelto da un `if` e un
    /// contatore che cresce solo a volte: ordinamenti, minimi, compattazioni.
    fn counting(&mut self) {
        let (n, a, b) = (self.name("k"), self.array(), self.array());
        let (m, c) = (format!("{n}m"), format!("{n}c"));
        let start = |g: &mut Gen| match g.rng.below(8) {
            0 => "8".to_string(),
            1 => literal(-1),
            2 => literal(i64::MAX - g.rng.below(2) as i64),
            _ => g.rng.below(3).to_string(),
        };
        let (from, with) = (start(self), start(self));
        self.line(format!("var {m} = {from}\nvar {c} = {with}"));
        let up = self.rng.chance(60);
        let top = self.rng.of(&["len(a)", "len(b)", "8", "7", "5", "9"]);
        let step = self.rng.of(&["1", "1", "1", "2", "3"]);
        let more = match self.rng.below(4) {
            0 => format!(" and {a}[{n}] != 77"),
            1 => format!(" and {a}[{m}] < 9223372036854775807"),
            _ => String::new(),
        };
        let whole = self.rng.chance(30);
        if whole {
            self.line(format!("for {n} in 0..{top} {{"));
        } else if up {
            let first = self.rng.of(&["0", "0", "1", "0 - 1"]);
            let op = self.rng.of(&["<", "<", "<", "<="]);
            self.line(format!("var {n} = {first}\nwhile {n} {op} {top}{more} {{"));
        } else {
            let last = self.rng.of(&["7", "7", "6", "len(a) - 1", "len(b)"]);
            let end = self.rng.of(&["> 0", ">= 0", ">= 0", "> 1", ">= 0 - 1"]);
            self.line(format!("var {n} = {last}\nwhile {n} {end}{more} {{"));
        }
        let v = self.var();
        for _ in 0..1 + self.rng.below(3) {
            let k = self.rng.of(&["1", "1", "1", "2"]);
            match self.rng.below(9) {
                0 | 1 => self.line(format!("if {a}[{n}] < {a}[{m}] {{\n{m} = {n}\n}}")),
                2 | 3 => self.line(format!(
                    "if {b}[{n}] % 2 == 0 {{\n{a}[{c}] = {b}[{n}] % 100\n{c} = {c} + {k}\n}}"
                )),
                4 => self.line(format!("{c} = {c} + {k}\n{v} = {v} % 100 + {b}[{c}] % 100")),
                5 => self.line(format!("{a}[{n}] += {n}")),
                6 => {
                    let t = self.name("t");
                    self.line(format!("let {t} = {n} * 2 - {n} + 0\n{b}[{t}] = {n}"));
                }
                7 => self.line(format!("if {a}[{n}] == 3 {{\nbreak\n}}")),
                _ => self.line(format!("{v} = {a}[{n}] % 9 + {b}[{m}] % 9")),
            }
        }
        if !whole {
            let op = if up { "+" } else { "-" };
            self.line(format!("{n} = {n} {op} {step}"));
        }
        self.line(format!("}}\nprint({m}, {c})"));
    }

    fn stmt(&mut self, depth: u32) {
        let v = self.var();
        let deep = depth < 3;
        if self.rng.chance(35) {
            let v = self.atom();
            self.probe(&v);
        }
        match self.rng.below(38) {
            35..=37 => self.counting(),
            33 | 34 => self.grouped(),
            24 | 25 => self.on_edge(),
            26 | 27 => self.sums(),
            28 => self.passing(),
            29 => {
                let (i, j, e) = (self.index(), self.index(), self.tame());
                self.line(format!("g[{i} % 3][{j}] = {e}"));
            }
            30 => {
                let (i, j) = (self.index(), self.index());
                self.line(format!("{v} = g[{i}][{j}]"));
            }
            31 => {
                // Dopo il valore viene il limite, ma l'overflow dell'indice prima.
                let (a, i, x) = (self.array(), self.index(), self.atom());
                let e = self.rng.of(&["10 / ", "a[", "len(b) % "]);
                let close = if e == "a[" { "]" } else { "" };
                self.line(format!("{a}[{i}] = {e}{x}{close}"));
            }
            32 if deep => {
                // Si esce con la condizione falsa, o con `break`.
                let k = self.value().max(0);
                self.line(format!("while {v} > {k} {{\n{v} = {v} / 2 - 1"));
                let (c, e) = (self.cond(), self.some());
                self.line(format!("if {c} {{\n{v} = {e}\nbreak\n}}\n}}"));
                self.probe(&v);
            }
            0..=2 => {
                let e = self.some();
                self.line(format!("{v} = {e}"));
            }
            3 | 4 => {
                let (a, i, e) = (self.array(), self.index(), self.some());
                self.line(format!("{a}[{i}] = {e}"));
            }
            5 | 6 => {
                let (a, i) = (self.array(), self.index());
                self.line(format!("{v} = {a}[{i}]"));
            }
            7 => {
                let (n, e) = (self.name("t"), self.some());
                self.line(format!("let {n} = {e}"));
                self.ints.push(n);
            }
            8 => {
                let (n, e) = (self.name("v"), self.tame());
                self.line(format!("var {n} = {e}"));
                self.ints.push(n.clone());
                self.vars.push(n);
            }
            9 | 10 if deep => {
                let c = self.cond();
                self.line(format!("if {c} {{"));
                self.block(depth + 1);
                if self.rng.chance(50) {
                    self.line("} else {");
                    self.block(depth + 1);
                }
                self.line("}");
            }
            11 | 12 if deep => {
                // Pochi giri, contati da una variabile a parte; il corpo cambia le altre.
                let (n, step) = (self.name("w"), self.rng.of(&[1, 2, 3]));
                let c = self.cond();
                self.line(format!("var {n} = 0"));
                self.line(format!("while {n} < {} and ({c}) {{", 3 * step));
                self.line(format!("{n} = {n} + {step}"));
                self.ints.push(n);
                self.loops += 1;
                self.block(depth + 1);
                self.loops -= 1;
                self.line("}");
            }
            13 | 14 if deep => {
                let n = self.name("i");
                let few = self.rng.below(5);
                let (lo, hi) = match self.rng.below(5) {
                    0 => ("0".into(), "len(a)".into()),
                    1 => {
                        let top = self.edge().min(i64::MAX - 6);
                        (literal(top), literal(top + few as i64))
                    }
                    2 => (format!("{v} % 5"), format!("{v} % 5 + {few}")),
                    3 => (literal(-2), few.to_string()),
                    _ => ("0".into(), few.to_string()),
                };
                self.line(format!("for {n} in {lo}..{hi} {{"));
                let kept = self.ints.len();
                self.ints.push(n);
                self.loops += 1;
                self.block(depth + 1);
                self.loops -= 1;
                self.ints.truncate(kept);
                self.line("}");
            }
            15 if self.loops > 0 => {
                let c = self.cond();
                let exit = self.rng.of(&["break", "continue"]);
                self.line(format!("if {c} {{\n{exit}\n}}"));
            }
            16 => {
                let (x, y) = (self.some(), self.tame());
                self.line(format!("{v} = plain({x}, {y})"));
            }
            17 => {
                let (a, x) = (self.array(), self.some());
                let i = self.index();
                self.line(format!("put(mut {a}, {i}, {x})"));
            }
            18 => {
                let x = self.some();
                self.line(format!("change(mut {v}, {x})"));
                self.probe(&v);
            }
            19 => match self.own.clone() {
                Some(own) => {
                    let (x, y) = (self.tame(), self.some());
                    self.line("if d > 0 {");
                    self.line(format!("{v} = {own}(d - 1, {x}, {y}, mut a, b)"));
                    self.line("}");
                }
                None => {
                    let (x, y) = (self.some(), self.tame());
                    let d = self.rng.below(4);
                    self.line(format!("{v} = deep({d}, {x}, {y}, mut a, b)"));
                }
            },
            20 => {
                let (x, y, k) = (self.expr(), self.tame(), self.rng.below(3));
                self.line(format!("rec.n = {x}\nrec.xs[{k}] = {y}"));
            }
            21 => {
                let i = self.index();
                self.line(format!("{v} = rec.n % 1000 + rec.xs[{i}]"));
            }
            22 => {
                let i = self.index();
                self.line(format!("{v} = text[{i}] * 31 + {v} % 1000"));
            }
            _ => {
                let e = self.tame();
                self.line(format!("print({v}, {e})"));
            }
        }
    }

    /// Il corpo di una funzione con `a: mut` e, se può, `b: mut`.
    fn body(&mut self, params: &[&str], count: u64) {
        self.ints = params.iter().map(|p| p.to_string()).collect();
        self.vars.clear();
        for (n, start) in ["p", "q", "s"].into_iter().zip([0, 1, 5]) {
            // `s` cresce e basta, se nessuno la tocca: mai negativa.
            let e = if self.rng.chance(50) {
                literal(start)
            } else {
                self.tame()
            };
            self.line(format!("var {n} = {e}"));
            self.ints.push(n.into());
            self.vars.push(n.into());
        }
        self.line("var g = [array(8, 1), array(8, 2), array(8, 3)]");
        self.line("var rec = Rec(n: 3, xs: [1, 2, 3])\nlet text = \"koli, intervalli e limiti\"");
        for _ in 0..count {
            self.stmt(0);
        }
        self.line("print(p, q, s, rec.n, rec.xs[0] + rec.xs[1] % 1000)");
    }
}

pub fn program(seed: u64) -> String {
    let mut g = Gen {
        rng: Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1),
        out: String::from("struct Rec { n: i64, xs: [i64] }\n"),
        ints: Vec::new(),
        vars: Vec::new(),
        loops: 0,
        names: 0,
        exact: Vec::new(),
        own: None,
    };
    g.rng.next();

    // Funzioni piccole: gli argomenti dicono gli intervalli dei parametri.
    g.ints = vec!["x".into(), "y".into()];
    let guard = literal(g.value());
    let (low, high) = (g.rng.of(&["x", "y", "x % 1000", "y / 2"]), g.modulus());
    g.line(format!(
        "fn plain(x: i64, y: i64) -> i64 {{\nif x < {guard} {{\nreturn {low}\n}}\n\
         return (x - y % 3) % {high}\n}}"
    ));
    let e = g.rng.of(&["x", "x % 97", "(x % 10007 + 10007) % 10007"]);
    let f = g.rng.of(&["i", "i + 1", "i - 1", "i + x % 2"]);
    g.line(format!(
        "fn put(v: mut [i64], i: i64, x: i64) {{\nif i < len(v) - 1 and i > 0 {{\nv[{f}] = {e}\n}}\n}}"
    ));
    let e = g.rng.of(&["n + d", "n % 1000 + d % 7", "d", "n / 2"]);
    g.line(format!(
        "fn change(n: mut i64, d: i64) {{\nif d != 0 {{\nn = {e}\n}}\n}}"
    ));

    // Chi tocca solo gli elementi, chi cambia la lunghezza, chi lo fa per altri.
    g.line("fn keep(v: mut [i64], i: i64, x: i64) {\nif i < len(v) {\nv[i] = x % 50\n}\n}");
    let when = g.rng.below(6);
    let grow = g.rng.of(&[
        "push(mut v, x)",
        "let last = pop(mut v)\nprint(last)",
        "v = [x]",
    ]);
    g.line(format!(
        "fn shrink(v: mut [i64], i: i64, x: i64) {{\nif i == {when} {{\n{grow}\n}}\n}}"
    ));
    let inner = g.rng.of(&["keep", "shrink"]);
    g.line(format!(
        "fn through(v: mut [i64], i: i64, x: i64) {{\n{inner}(mut v, i, x)\n}}"
    ));

    g.own = Some("deep".into());
    g.line("fn deep(d: i64, x: i64, y: i64, a: mut [i64], c: [i64]) -> i64 {\nvar b = copy(c)");
    let count = 1 + g.rng.below(3);
    g.body(&["d", "x", "y"], count);
    let e = g.tame();
    g.line(format!("return {e}\n}}"));

    g.own = None;
    // Valori che a compilazione non si conoscono.
    g.line("fn run(x: i64, y: i64, z: i64) {");
    let fill = [g.value(), g.rng.below(50) as i64].map(literal);
    let (one, two) = (g.rng.of(&[0, 1]), g.rng.of(&[0, 1]));
    g.line(format!(
        "var a = array(8, {})\nvar b = array(8, {})",
        fill[one], fill[two]
    ));
    let count = 2 + g.rng.below(6);
    let values: Vec<i64> = (0..3).map(|_| g.value()).collect();
    g.exact = ["x", "y", "z"].into_iter().zip(values.clone()).collect();
    g.body(&["x", "y", "z"], count);
    g.line("for i in 0..len(a) {\nprint(a[i])\n}\nfor i in 0..len(b) {\nprint(b[i])\n}\n}");

    let _ = writeln!(g.out, "fn main() {{");
    for n in 0..1 + g.rng.below(2) {
        let v: Vec<String> = (0..3)
            .map(|k| {
                let v = if n == 0 { values[k] } else { g.value() };
                if g.rng.chance(50) {
                    format!("parse_i64(\"{v}\") else 0")
                } else {
                    literal(v)
                }
            })
            .collect();
        for (n, v) in ["x", "y", "z"].into_iter().zip(&v) {
            g.names += 1;
            let _ = writeln!(g.out, "let {n}{} = {v}", g.names);
            g.ints.push(format!("{n}{}", g.names));
        }
        let args = g.ints.split_off(g.ints.len() - 3);
        let _ = writeln!(g.out, "run({})", args.join(", "));
    }
    g.out.push_str("}\n");
    g.out
}
