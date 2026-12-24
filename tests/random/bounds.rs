//! Programmi casuali per la versione veloce a numeri piccoli: valori intorno
//! alle potenze di due, dove si decide se un controllo si può togliere. Ogni
//! programma fa poco, perché il primo trap lo ferma.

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

    fn of<const N: usize>(&mut self, v: [i64; N]) -> i64 {
        v[self.below(N as u64) as usize]
    }
}

struct Gen {
    rng: Rng,
    /// La potenza di due intorno a cui stanno i valori del programma.
    k: u32,
}

fn literal(v: i64) -> String {
    match v {
        i64::MIN => "(0 - 9223372036854775807 - 1)".into(),
        v if v < 0 => format!("(0 - {})", -v),
        v => v.to_string(),
    }
}

impl Gen {
    fn power(k: u32) -> i64 {
        1i64 << k.min(62)
    }

    /// Un valore al confine: intorno a 2^k, a 2^31, a 2^62, a `i64::MAX`.
    fn edge(&mut self) -> i64 {
        let base = match self.rng.below(10) {
            0 => Self::power(31),
            1 => Self::power(62),
            2 => return i64::MAX - self.rng.below(3) as i64,
            3 => Self::power(self.k - 1),
            _ => Self::power(self.k),
        };
        base + self.rng.of([-2, -1, 0, 0, 1])
    }

    /// Un argomento o un invariante: spesso piccolo, se no al confine.
    fn value(&mut self) -> i64 {
        match self.rng.below(100) {
            0..=44 => self.rng.below(40) as i64,
            45..=54 => -(self.rng.below(40) as i64),
            55..=57 => i64::MIN,
            58..=62 => -self.edge(),
            63..=67 => 0,
            _ => self.edge(),
        }
    }

    /// `2^(63 - k)` e vicini: il prodotto con un valore vicino a 2^k sta al limite.
    fn factor(&mut self) -> i64 {
        let e = 63 - self.k;
        match self.rng.below(5) {
            0 => Self::power(e) - 1,
            1 => Self::power(e),
            2 => Self::power(e + 1) + 1,
            3 => 3,
            _ => Self::power(e) + 1,
        }
    }

    /// Un'espressione che vicino al confine trabocca, sugli atomi dati.
    fn risky(&mut self, atoms: &[String]) -> String {
        let a = atoms[self.rng.below(atoms.len() as u64) as usize].clone();
        let b = atoms[self.rng.below(atoms.len() as u64) as usize].clone();
        let c = literal(self.factor());
        match self.rng.below(12) {
            0 => format!("{a} * {c}"),
            1 => format!("{a} * {b}"),
            2 => {
                let top = literal(i64::MAX - self.edge().clamp(0, i64::MAX - 1));
                format!("{a} + {top}")
            }
            3 => format!("(0 - {a}) * {c} - {b}"),
            4 => format!("{a} * ({b} + 1) / 2"),
            5 => format!("{} - {a} * {c}", literal(self.edge())),
            6 => format!("({a} * {c}) % 1024 + {b}"),
            7 => format!("({a} + {b}) * {c} / 8"),
            8 => format!("{a} / 4 + {b} % 16 + {a} * {c}"),
            9 => format!("{a} / ({b}) + 1"),
            10 => format!("({a} * {c}) % ({b})"),
            _ => format!("{a} * {a} + {a} + {b}"),
        }
    }

    /// Un'espressione che quasi mai trabocca.
    fn mild(&mut self, atoms: &[String]) -> String {
        let a = atoms[self.rng.below(atoms.len() as u64) as usize].clone();
        let b = atoms[self.rng.below(atoms.len() as u64) as usize].clone();
        let d = literal(self.rng.of([1, 2, 4, 1024, 7, 1000003, -1, -5]));
        match self.rng.below(7) {
            0 => format!("{a} % 1000 + {b} % 1000"),
            1 => format!("{a} / {d}"),
            2 => format!("{a} % {d}"),
            3 => format!("({a} % 4096) * ({b} % 4096) % 8"),
            4 => format!("{a} / ({b})"),
            5 => format!("{a} % ({b})"),
            _ => format!("({a} % 65536) * 65537 + {b} % 3"),
        }
    }

    fn expr(&mut self, atoms: &[String]) -> String {
        if self.rng.chance(45) {
            self.risky(atoms)
        } else {
            self.mild(atoms)
        }
    }

    /// Funzioni di soli `let`, `return` e aritmetica.
    fn leaves(&mut self, out: &mut String, count: u64) {
        for f in 0..count {
            let mut atoms = vec!["a".to_string(), "b".to_string()];
            let _ = writeln!(out, "fn h{f}(a: i64, b: i64) -> i64 {{");
            for l in 0..self.rng.below(3) {
                let e = self.expr(&atoms);
                let _ = writeln!(out, "let t{l} = {e}");
                atoms.push(format!("t{l}"));
            }
            let e = self.expr(&atoms);
            let _ = writeln!(out, "return {e}\n}}");
        }
        // Come `a_ij`: una somma, un prodotto e un risultato `f64`.
        out.push_str(
            "fn hf(i: i64, j: i64) -> f64 {\nlet s = i + j\n\
             return 1.0 / to_f64(s * (s + 1) / 2 + i + 1)\n}\n",
        );
    }

    /// Gli estremi di un ciclo: pochi giri, a volte nessuno.
    fn range(&mut self) -> (String, String) {
        let few = self.rng.below(5) as i64;
        match self.rng.below(12) {
            0..=2 => ("0".into(), few.to_string()),
            3 => ("m".into(), "m".into()),
            4 => ("m".into(), format!("m - {few}")),
            5..=8 => {
                let top = self.edge().min(i64::MAX - 8);
                let lo = literal(top - few);
                let hi = literal(top + self.rng.of([0, 0, 1, 2]));
                (lo, hi)
            }
            9 => (literal(-few), literal(few)),
            10 => ("n".into(), format!("n + {few}")),
            _ => ("0".into(), "len(a)".into()),
        }
    }

    /// Il corpo di un ciclo sulla variabile `j`.
    fn body(&mut self, out: &mut String, atoms: &[String], lo: &str, leaves: u64, ret: bool) {
        let mut atoms = atoms.to_vec();
        atoms.push("j".into());
        for s in 0..1 + self.rng.below(3) {
            match self.rng.below(12) {
                0 => {
                    let e = self.expr(&atoms);
                    let _ = writeln!(out, "let u{s} = {e}\nr += u{s} % 1000003");
                    atoms.push(format!("u{s}"));
                }
                1 | 2 => {
                    let f = self.rng.below(leaves);
                    let (x, y) = (self.arg(&atoms), self.arg(&atoms));
                    let _ = writeln!(out, "r += h{f}({x}, {y}) % 1000003");
                }
                3 => {
                    let (x, y) = (self.arg(&atoms), self.arg(&atoms));
                    let _ = writeln!(out, "g = g + hf({x}, {y})");
                }
                4 => {
                    // `a[j + off]` con `off` negativo: dentro quando `j` parte da `lo`.
                    let back = self.rng.below(3);
                    if self.rng.chance(50) {
                        let _ = writeln!(out, "r += a[j - ({lo}) + {back}]");
                    } else {
                        let _ = writeln!(out, "a[j - ({lo}) + {back}] = j % 100");
                    }
                }
                5 => {
                    let _ = writeln!(out, "if j % 3 == 1 {{\ncontinue\n}}");
                }
                6 => {
                    let e = self.mild(&atoms);
                    let _ = writeln!(out, "if ({e}) % 5 == 0 {{\nbreak\n}}");
                }
                7 if ret => {
                    let e = self.mild(&atoms);
                    let _ = writeln!(out, "if ({e}) % 7 == 0 {{\nreturn r\n}}");
                }
                8 => {
                    // Una variabile che cambia nel ciclo: sconosciuta.
                    let e = self.mild(&atoms);
                    let _ = writeln!(out, "w = w % 1000 + ({e}) % 1000");
                    let _ = writeln!(out, "r += w * {}", literal(self.factor()));
                }
                9 => {
                    let (c, e) = (self.mild(&atoms), self.expr(&atoms));
                    let _ = writeln!(out, "if ({c}) % 2 == 0 {{\nr += ({e}) % 1000003\n}}");
                }
                _ => {
                    let e = self.expr(&atoms);
                    let _ = writeln!(out, "r += ({e}) % 1000003");
                }
            }
        }
    }

    fn arg(&mut self, atoms: &[String]) -> String {
        let a = atoms[self.rng.below(atoms.len() as u64) as usize].clone();
        match self.rng.below(8) {
            0 => format!("{a} + 1"),
            1 => format!("{a} * 2"),
            2 => format!("{a} % 100"),
            3 => literal(self.value()),
            _ => a,
        }
    }

    /// Un ciclo, da solo o dentro un altro.
    fn looping(&mut self, out: &mut String, atoms: &[String], leaves: u64, ret: bool) {
        let (lo, hi) = self.range();
        let nested = self.rng.chance(25);
        let mut atoms = atoms.to_vec();
        if nested {
            let from = self.value().clamp(i64::MIN + 8, i64::MAX - 8);
            let _ = writeln!(out, "for i in {}..{} {{", literal(from), literal(from + 2));
            atoms.push("i".into());
        }
        let _ = writeln!(out, "for j in {lo}..{hi} {{");
        self.body(out, &atoms, &lo, leaves, ret);
        out.push_str("}\n");
        if nested {
            out.push_str("}\n");
        }
    }
}

pub fn program(seed: u64) -> String {
    let mut g = Gen {
        rng: Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1),
        k: 0,
    };
    g.rng.next();
    g.k = match g.rng.below(8) {
        0 => 31 + g.rng.below(2) as u32,
        1 => 19 + g.rng.below(3) as u32,
        _ => 20 + g.rng.below(25) as u32,
    };
    let mut out = String::new();
    let leaves = 1 + g.rng.below(3);
    g.leaves(&mut out, leaves);
    let par = g.rng.chance(20);
    let atoms: Vec<String> = ["x", "y", "z", "m", "n"].map(String::from).to_vec();
    // Invarianti che arrivano come parametri: a compilazione non si conoscono.
    out.push_str("fn run(x: i64, y: i64, z: i64, m: i64, n: i64) -> i64 {\n");
    if par {
        out.push_str("var rows = array(3, 0)\npar for p in 0..3, row in mut rows by 1 {\n");
        out.push_str("var a = array(8, 3)\nvar r = 0\nvar g = 0.0\nvar w = p\n");
        let mut atoms = atoms.clone();
        atoms.push("p".into());
        g.looping(&mut out, &atoms, leaves, false);
        out.push_str("row[0] = r % 1000003 + to_i64(g * 1000.0) % 1000 + w % 7 + a[1]\n}\n");
    }
    // Dopo il `par for`: un nome non si può ridichiarare dentro un blocco.
    out.push_str("var a = array(8, 3)\nvar r = 0\nvar g = 0.0\nvar w = 1\n");
    if par {
        out.push_str("for q in 0..3 {\nr += rows[q]\n}\n");
    }
    for _ in 0..1 + g.rng.below(2) {
        g.looping(&mut out, &atoms, leaves, true);
    }
    out.push_str("for q in 0..len(a) {\nr += a[q] * (q + 1)\n}\n");
    out.push_str("print(g)\nprint(w)\nreturn r\n}\n");
    out.push_str("fn main() {\n");
    let values: Vec<String> = (0..5).map(|_| literal(g.value())).collect();
    let _ = writeln!(out, "print(run({}))", values.join(", "));
    out.push_str("}\n");
    out
}
