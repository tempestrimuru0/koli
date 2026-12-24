//! Ogni esempio completo di `docs/AI-GUIDE.md` si compila e stampa ciò che la guida dice.

use std::path::Path;
use std::process::Command;

#[test]
fn every_example_of_the_guide() {
    let guide = Path::new(env!("CARGO_MANIFEST_DIR")).join("docs/AI-GUIDE.md");
    let guide = std::fs::read_to_string(guide)
        .expect("guida")
        .replace("\r\n", "\n");
    let dir = std::env::temp_dir().join(format!("koli-guida-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("cartella");
    let (mut count, mut failures) = (0, Vec::new());
    for part in guide.split("```koli\n").skip(1) {
        let Some((code, rest)) = part.split_once("```\n\n```output\n") else {
            continue;
        };
        // Un esempio senza uscita non deve prendere quella dell'esempio dopo.
        if code.contains("```") {
            continue;
        }
        let (wanted, _) = rest.split_once("```").expect("uscita chiusa");
        count += 1;
        let file = dir.join(format!("esempio{count}.koli"));
        std::fs::write(&file, code).expect("esempio");
        let o = Command::new(env!("CARGO_BIN_EXE_koli"))
            .arg("run")
            .arg(&file)
            .output()
            .expect("koli");
        let got = String::from_utf8_lossy(&o.stdout);
        if !o.status.success() || got != wanted {
            let err = String::from_utf8_lossy(&o.stderr);
            failures.push(format!(
                "esempio {count}: atteso\n{wanted}\nottenuto\n{got}{err}"
            ));
        }
    }
    std::fs::remove_dir_all(&dir).expect("pulizia");
    assert!(count >= 6, "solo {count} esempi trovati");
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
