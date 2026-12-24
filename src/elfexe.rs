//! L'eseguibile di `koli build` su Linux: il programma base, poi codice e costanti,
//! ciascuno a un multiplo di pagina, poi la coda che dice dove sono. Le intestazioni
//! ELF non si toccano: ciò che segue lo mappa il programma base.

use crate::pe::{place, Object};
use crate::shared::tail;

/// L'eseguibile: il programma base `stub` con il codice di `object`. `file` e `src`
/// servono alle posizioni dei trap.
pub fn link(stub: &[u8], object: &Object, file: &str, src: &str) -> Result<Vec<u8>, String> {
    if !stub.starts_with(b"\x7fELF\x02\x01") {
        return Err("the base program is not a valid x64 executable".into());
    }
    let placed = place(object, file, src, 0, tail::PAGE)?;
    let mut out = stub.to_vec();
    out.resize(out.len().next_multiple_of(tail::PAGE), 0);
    let payload = out.len();
    out.extend_from_slice(&placed.text);
    out.resize(payload + placed.const_rva, 0);
    out.extend_from_slice(&placed.constants);
    let mut words = [0; tail::WORDS];
    words[tail::PAYLOAD] = payload as u64;
    words[tail::CONSTANTS] = placed.const_rva as u64;
    words[tail::SLOTS] = placed.data_rva as u64;
    words[tail::END] = (placed.data_rva + placed.slots).next_multiple_of(tail::PAGE) as u64;
    words[tail::MAGIC_WORD] = tail::MAGIC;
    for word in words {
        out.extend_from_slice(&word.to_le_bytes());
    }
    Ok(out)
}
