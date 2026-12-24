//! La libreria di prova di `tests/ffi.rs`: un po' di ogni tipo.

koli_ffi::export! {
    fn add(a: i64, b: i64) -> i64 {
        a.wrapping_add(b)
    }
    fn halve(x: f64) -> f64 {
        x / 2.0
    }
    fn flip(b: bool) -> bool {
        !b
    }
    fn shout(s: &str) -> String {
        s.to_uppercase()
    }
    fn name() -> &'static str {
        "probe"
    }
    fn count_bytes(s: &[u8]) -> i64 {
        s.len() as i64
    }
    fn not_utf8(n: i64) -> Vec<u8> {
        vec![0xff; n as usize]
    }
    fn sum(a: &[i64]) -> i64 {
        a.iter().sum()
    }
    fn total(a: &[f64]) -> f64 {
        a.iter().sum()
    }
    fn glue(parts: Vec<&str>, sep: &str) -> String {
        parts.join(sep)
    }
    fn range(n: i64) -> Vec<i64> {
        (0..n).collect()
    }
    fn halves(n: i64) -> Vec<f64> {
        (0..n).map(|i| i as f64 / 2.0).collect()
    }
    fn stars(n: i64) -> Vec<String> {
        (0..n).map(|i| "*".repeat(i as usize * 7)).collect()
    }
    fn nothing() {}
    fn maybe(n: i64) -> Option<i64> {
        (n > 0).then_some(n)
    }
    fn maybe_f(n: i64) -> Option<f64> {
        (n > 0).then_some(1.5)
    }
    fn maybe_b(n: i64) -> Option<bool> {
        (n > 0).then_some(true)
    }
    fn maybe_s(n: i64) -> Option<String> {
        (n > 0).then(|| "y".repeat(n as usize))
    }
    fn maybe_list(n: i64) -> Option<Vec<i64>> {
        (n >= 0).then(|| (0..n).collect())
    }
    fn parse(s: &str) -> Result<i64, std::num::ParseIntError> {
        s.parse()
    }
    fn check_f(n: i64) -> Result<f64, String> {
        if n > 0 { Ok(2.5) } else { Err("no".into()) }
    }
    fn check_b(n: i64) -> Result<bool, String> {
        if n > 0 { Ok(true) } else { Err("a rather long error message".into()) }
    }
    fn word(n: i64) -> Result<String, String> {
        if n > 0 { Ok("w".repeat(n as usize)) } else { Err("empty".into()) }
    }
    fn words(n: i64) -> Result<Vec<String>, String> {
        if n >= 0 { Ok(vec!["word".into(); n as usize]) } else { Err("negative".into()) }
    }
    fn positive(n: i64) -> Result<(), String> {
        if n > 0 { Ok(()) } else { Err(format!("{n} is not positive")) }
    }
    fn boom(s: &str) -> i64 {
        panic!("boom: {s}")
    }
}
