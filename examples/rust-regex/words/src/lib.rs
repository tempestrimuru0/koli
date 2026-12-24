//! The `regex` crate, seen from koli.

use regex::Regex;

koli_ffi::export! {
    fn is_match(pattern: &str, text: &str) -> Result<bool, regex::Error> {
        Ok(Regex::new(pattern)?.is_match(text))
    }

    fn find_all(pattern: &str, text: &str) -> Result<Vec<String>, regex::Error> {
        let found = Regex::new(pattern)?;
        Ok(found.find_iter(text).map(|m| m.as_str().to_string()).collect())
    }
}
