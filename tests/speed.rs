//! La velocità del motore LLVM senza misurare tempi. Un segno perso per strada
//! (`nsw`, un puntatore, un attributo del runtime) non cambia l'output e nessun altro
//! test se ne accorge, ma può rendere un programma molto più lento. Si guardano due
//! cose in tre benchmark: nell'IR ottimizzato i cicli interni, cioè l'effetto, e in
//! quello dato a LLVM i segni, cioè la causa: un segno può non contare oggi qui e
//! contare in un altro programma.

use std::collections::{BTreeSet, HashMap};
use std::path::Path;
use std::process::Command;

/// Un ciclo senza cicli dentro.
#[derive(Debug)]
struct Loop {
    loads: usize,
    stores: usize,
    /// Salti verso un trap o verso il codice raro.
    guards: usize,
    /// Operazioni su due `double` insieme.
    vector: bool,
    multiplies: usize,
    divides: usize,
}

/// L'IR di un benchmark, `ll` com'è dato a LLVM o `opt.ll` ottimizzato; `None` se
/// LLVM non c'è.
fn ir(name: &str, kind: &str) -> Option<String> {
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join(name);
    // Ogni test ha i suoi file: girano insieme.
    let prefix = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!(
        "speed-{}-{}",
        source
            .with_extension("")
            .to_string_lossy()
            .replace(|c: char| !c.is_ascii_alphanumeric(), "-"),
        kind.replace('.', "-")
    ));
    let o = Command::new(env!("CARGO_BIN_EXE_koli"))
        .args(["run", "--llvm", "--llvm-emit"])
        .args([&prefix, &source])
        .output()
        .expect("avvio di koli");
    let err = String::from_utf8_lossy(&o.stderr);
    if err.contains("LLVM not found") {
        return None;
    }
    assert!(o.status.success(), "{name}: {err}");
    Some(std::fs::read_to_string(prefix.with_extension(kind)).expect("IR"))
}

/// I cicli più interni di una funzione: per ogni arco all'indietro verso un blocco
/// che domina la partenza, i blocchi che tornano lì; si tengono quelli che non ne
/// contengono altri.
fn inner_loops(function: &[&str]) -> Vec<Loop> {
    let mut blocks: Vec<(String, Vec<&str>)> = vec![(String::new(), Vec::new())];
    for &line in function {
        match line.split_once(':') {
            Some((label, _)) if !line.starts_with(' ') => {
                blocks.push((label.to_string(), Vec::new()));
            }
            _ => blocks.last_mut().expect("blocco").1.push(line),
        }
    }
    // Il blocco d'ingresso può non avere un'etichetta.
    if blocks[0].1.is_empty() {
        blocks.remove(0);
    }
    let index: HashMap<&str, usize> = blocks
        .iter()
        .enumerate()
        .map(|(i, b)| (b.0.as_str(), i))
        .collect();
    let next: Vec<Vec<usize>> = blocks
        .iter()
        .map(|(_, lines)| {
            lines
                .iter()
                .flat_map(|l| l.split("label %").skip(1))
                .map(|x| {
                    let end = x
                        .find(|c: char| !(c.is_alphanumeric() || "._-$".contains(c)))
                        .unwrap_or(x.len());
                    index[&x[..end]]
                })
                .collect()
        })
        .collect();
    let mut previous = vec![Vec::new(); blocks.len()];
    for (b, to) in next.iter().enumerate() {
        for &t in to {
            previous[t].push(b);
        }
    }
    let all: BTreeSet<usize> = (0..blocks.len()).collect();
    let mut dominators = vec![all; blocks.len()];
    dominators[0] = BTreeSet::from([0]);
    let mut changed = true;
    while changed {
        changed = false;
        for b in 1..blocks.len() {
            let mut new: Option<BTreeSet<usize>> = None;
            for &p in &previous[b] {
                new = Some(match new {
                    Some(n) => n.intersection(&dominators[p]).copied().collect(),
                    None => dominators[p].clone(),
                });
            }
            let mut new = new.unwrap_or_default();
            new.insert(b);
            if new != dominators[b] {
                dominators[b] = new;
                changed = true;
            }
        }
    }
    let mut loops: HashMap<usize, BTreeSet<usize>> = HashMap::new();
    for (b, to) in next.iter().enumerate() {
        for &head in to.iter().filter(|&&h| dominators[b].contains(&h)) {
            let body = loops.entry(head).or_insert_with(|| BTreeSet::from([head]));
            let mut todo = vec![b];
            while let Some(x) = todo.pop() {
                if body.insert(x) {
                    todo.extend(&previous[x]);
                }
            }
        }
    }
    loops
        .iter()
        .filter(|(&h, body)| !loops.keys().any(|&o| o != h && body.contains(&o)))
        .map(|(_, body)| {
            let lines = || body.iter().flat_map(|&b| blocks[b].1.iter());
            Loop {
                multiplies: lines().filter(|l| l.contains(" fmul ")).count(),
                divides: lines().filter(|l| l.contains(" fdiv ")).count(),
                loads: lines().filter(|l| l.contains(" = load ")).count(),
                stores: lines().filter(|l| l.starts_with("  store ")).count(),
                guards: lines().filter(|l| l.contains("!prof")).count(),
                vector: lines().any(|l| {
                    [" fadd ", " fsub ", " fmul "]
                        .iter()
                        .any(|op| l.contains(op))
                        && l.contains("x double>")
                }),
            }
        })
        .collect()
}

fn all_inner_loops(ir: &str) -> Vec<Loop> {
    let lines: Vec<&str> = ir.lines().collect();
    let mut out = Vec::new();
    let mut start = None;
    for (i, line) in lines.iter().enumerate() {
        if line.starts_with("define ") {
            start = Some(i + 1);
        } else if *line == "}" {
            if let Some(from) = start.take() {
                out.extend(inner_loops(&lines[from..i]));
            }
        }
    }
    out
}

fn expect(name: &str, what: &str, wanted: impl Fn(&Loop) -> bool) {
    let Some(ir) = ir(name, "opt.ll") else {
        return;
    };
    let loops = all_inner_loops(&ir);
    assert!(
        loops.iter().any(wanted),
        "{name}: manca {what}. Cicli interni: {loops:#?}"
    );
}

/// La cella di `lev`: tre letture, `a[i - 1]` fuori dal ciclo, e i soli tre controlli
/// di overflow: quelli sugli indici, anche dei testi, li raggruppa `group`.
#[test]
fn levenshtein_inner_loop() {
    expect(
        "bench/difficili/koli/levenshtein.koli",
        "il ciclo con 3 letture e al più 3 guardie",
        |l| l.loads == 3 && l.stores == 1 && l.guards <= 3,
    );
}

#[test]
fn lu_inner_loop_is_a_vector() {
    expect(
        "bench/difficili/koli/lu.koli",
        "il ciclo vettoriale senza guardie",
        |l| l.vector && l.guards == 0 && l.stores > 0,
    );
}

#[test]
fn matmul_inner_loop_is_a_vector() {
    expect(
        "bench/koli/matmul.koli",
        "il ciclo vettoriale senza guardie",
        |l| l.vector && l.guards == 0 && l.stores > 0,
    );
}

/// `a_ij` integrata con la gemella senza controlli: nessuna guardia nei cicli
/// che dividono.
#[test]
fn spectral_inner_loops_have_no_checks() {
    let Some(ir) = ir("bench/difficili/koli/spectral.koli", "opt.ll") else {
        return;
    };
    let dividing: Vec<Loop> = all_inner_loops(&ir)
        .into_iter()
        .filter(|l| l.divides > 0)
        .collect();
    assert!(
        !dividing.is_empty() && dividing.iter().all(|l| l.guards == 0),
        "cicli con `fdiv`: {dividing:#?}"
    );
}

/// La condizione del `while` scritta una volta: `zr * zr` e `zi * zi` si
/// calcolano una volta a giro. Nell'IR i prodotti sono quattro; `2.0 * zr`
/// diventa una somma nel codice macchina, dove restano tre `mulsd`.
#[test]
fn mandel_multiplies_three_times() {
    expect(
        "bench/difficili/koli/mandel_par.koli",
        "il ciclo con 4 `fmul`",
        |l| l.multiplies == 4,
    );
}

/// I segni del traduttore nell'IR non ottimizzato, almeno quanti sono. Se `codegen`
/// cambia e ne servono meno, si aggiornano i numeri dopo aver misurato i tempi.
fn marks(name: &str, nsw: usize, inbounds: usize, unpredictable: usize) {
    let Some(text) = ir(name, "ll") else {
        return;
    };
    let lines = |what: &str| text.lines().filter(|l| l.contains(what)).count();
    for (what, at_least) in [
        (" nsw ", nsw),
        ("getelementptr inbounds nuw", inbounds),
        ("!unpredictable !", unpredictable),
    ] {
        assert!(
            lines(what) >= at_least,
            "{name}: `{what}` {} volte, erano {at_least}",
            lines(what)
        );
    }
    // Senza, LLVM suppone che un array liberato si raggiunga ancora.
    for attribute in [
        "@koli_free(ptr captures(none),",
        "declare noalias nonnull ptr @koli_alloc(",
    ] {
        assert!(lines(attribute) == 1, "{name}: manca `{attribute}`");
    }
}

#[test]
fn levenshtein_marks() {
    marks("bench/difficili/koli/levenshtein.koli", 41, 31, 6);
}

#[test]
fn lu_marks() {
    marks("bench/difficili/koli/lu.koli", 84, 39, 6);
}

#[test]
fn matmul_marks() {
    marks("bench/koli/matmul.koli", 36, 12, 0);
}

/// Con le righe scambiate invece che copiate, `prev` e `cur` sono distinti solo per
/// gli scope di alias: senza, la cella rilegge `a[i - 1]`, le lunghezze e
/// `prev[j - 1]`.
#[test]
fn levenshtein_with_swapped_rows() {
    expect(
        "bench/gara/koli/levenshtein.koli",
        "il ciclo con 3 letture",
        |l| l.loads == 3 && l.stores == 1 && l.guards <= 3,
    );
}

/// Solo un `main` lunghissimo e senza cicli rinuncia alle ottimizzazioni: una funzione
/// che può girare molte volte no, per quanto sia lunga.
#[test]
fn only_a_huge_main_is_not_optimized() {
    let prints = |n: usize| -> String {
        (0..n)
            .map(|i| format!("    print(n * {i}, \" \", n + {i})\n"))
            .collect()
    };
    let recursive = format!(
        "fn deep(n: i64) -> i64 {{\n{}    if n == 0 {{\n        return 7\n    }}\n    \
         return deep(n - 1)\n}}\n",
        prints(700)
    );
    let main = |tail: &str| format!("fn main() {{\n    let n = 1\n{}{tail}}}\n", prints(700));
    let cycle = "    for i in 0..3 {\n        print(i)\n    }\n";
    let cases = [
        ("lungo", recursive + &main("    print(deep(n))\n"), 1),
        ("ciclo", main(cycle), 0),
        ("corto", "fn main() {\n    print(1)\n}\n".to_string(), 0),
    ];
    for (name, program, want) in cases {
        let file = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("speed-{name}.koli"));
        std::fs::write(&file, program).expect("scrittura");
        let Some(ir) = ir(file.to_str().expect("UTF-8"), "ll") else {
            return;
        };
        let slow: Vec<&str> = ir.lines().filter(|l| l.contains(" optnone ")).collect();
        assert_eq!(slow.len(), want, "{name}: {slow:?}");
        assert!(slow.iter().all(|l| l.contains(" @f1(")), "{slow:?}");
        let longest = ir.split("\ndefine ").map(|f| f.lines().count()).max();
        assert!(
            name == "corto" || longest > Some(15_000),
            "{name}: {longest:?}"
        );
    }
}
