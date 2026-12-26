//! L'eseguibile: il programma base più il codice di un programma, in tre sezioni PE.
//! Qui non c'è niente di Cranelift: chiunque generi codice macchina x86-64 lo consegna
//! come `Object`. Tutti i riferimenti sono relativi a chi li fa, quindi il codice non
//! va riposizionato al caricamento e non servono linker né librerie di importazione.

use crate::shared::{header, runtime_symbols, CODE_SECTION, CONST_SECTION, DATA_SECTION, TYPES};

/// Ciò a cui si riferisce un campo di 4 byte del codice.
pub enum Target {
    /// Una posizione in `Object::code`.
    Code(usize),
    /// Una posizione in `Object::data`.
    Data(usize),
    /// La parola in cui il programma base mette, all'avvio, l'indirizzo di questo
    /// simbolo: una funzione del runtime o la tabella dei tipi.
    Slot(String),
}

/// Un riferimento: in `code[at..at + 4]` va `bersaglio + addend - posizione di at`.
pub struct Ref {
    pub at: usize,
    pub target: Target,
    pub addend: i64,
}

/// Il codice di un programma, già disposto ma non ancora collocato.
pub struct Object {
    pub code: Vec<u8>,
    /// Dati in sola lettura, allineati a 16 nell'eseguibile.
    pub data: Vec<u8>,
    pub refs: Vec<Ref>,
    /// Riferimenti dentro `data`, con `at` contato dall'inizio dei dati: le tabelle
    /// di salto di LLVM. Cranelift non ne ha.
    pub data_refs: Vec<Ref>,
    /// La funzione da chiamare, `extern "C" fn()`, in `code`.
    pub entry: usize,
    /// I descrittori dei tipi di elemento, come li scrive `heap::encode`.
    pub types: Vec<u8>,
}

/// Stesse righe e stesse colonne del sorgente, senza il suo testo: di ogni carattere
/// resta solo quanti byte occupa.
fn skeleton(src: &str) -> String {
    src.chars()
        .map(|c| match (c, c.len_utf8()) {
            ('\n', _) => '\n',
            (_, 1) => 'x',
            (_, 2) => 'é',
            (_, 3) => '€',
            _ => '𝄞',
        })
        .collect()
}

fn align(value: usize, to: usize) -> usize {
    value.next_multiple_of(to.max(1))
}

/// Aggiunge `bytes` al blocco, allineati, e ritorna dove iniziano.
fn append(block: &mut Vec<u8>, alignment: usize, bytes: &[u8]) -> usize {
    block.resize(align(block.len(), alignment), 0);
    let at = block.len();
    block.extend_from_slice(bytes);
    at
}

fn get16(b: &[u8], at: usize) -> usize {
    usize::from(u16::from_le_bytes([b[at], b[at + 1]]))
}

fn get32(b: &[u8], at: usize) -> usize {
    u32::from_le_bytes(b[at..at + 4].try_into().expect("4 byte")) as usize
}

fn put32(b: &mut [u8], at: usize, value: usize) -> Result<(), String> {
    let value = u32::try_from(value).map_err(|_| "executable too large")?;
    b[at..at + 4].copy_from_slice(&value.to_le_bytes());
    Ok(())
}

/// Le intestazioni del programma base che servono per aggiungere sezioni.
struct Pe {
    /// Posizione di `NumberOfSections` e dell'intestazione facoltativa.
    count: usize,
    optional: usize,
    /// Dove va la prossima intestazione di sezione.
    next_header: usize,
    section_alignment: usize,
    file_alignment: usize,
    /// Primo indirizzo libero nell'immagine.
    end: usize,
}

impl Pe {
    fn read(b: &[u8]) -> Result<Pe, String> {
        let bad = || "the base program is not a valid x64 executable".to_string();
        if b.len() < 0x200 || &b[..2] != b"MZ" {
            return Err(bad());
        }
        let pe = get32(b, 0x3c);
        if b.get(pe..pe + 4) != Some(b"PE\0\0") || get16(b, pe + 4) != 0x8664 {
            return Err(bad());
        }
        let count = pe + 6;
        let sections = get16(b, count);
        let optional = pe + 24;
        let table = optional + get16(b, pe + 20);
        let next_header = table + 40 * sections;
        let headers = get32(b, optional + 60);
        let room = b.get(next_header..next_header + 3 * 40);
        if next_header + 3 * 40 > headers || !room.is_some_and(|r| r.iter().all(|&x| x == 0)) {
            return Err("the base program has no room for more sections".into());
        }
        let end = (0..sections)
            .map(|i| {
                let s = table + 40 * i;
                get32(b, s + 12) + get32(b, s + 8)
            })
            .max()
            .ok_or_else(bad)?;
        Ok(Pe {
            count,
            optional,
            next_header,
            section_alignment: get32(b, optional + 32),
            file_alignment: get32(b, optional + 36),
            end,
        })
    }
}

const CODE: usize = 0x6000_0020;
const CONSTANTS: usize = 0x4000_0040;
const DATA: usize = 0xC000_0040;

/// Codice e costanti di un eseguibile con i riferimenti risolti: uguali nel PE e
/// nell'ELF. Gli indirizzi sono relativi all'origine del programma caricato.
pub struct Placed {
    pub text: Vec<u8>,
    pub constants: Vec<u8>,
    /// I posti che il programma base riempie all'avvio: quanti byte e dove.
    pub slots: usize,
    pub const_rva: usize,
    pub data_rva: usize,
}

/// Dispone `object` a partire da `text_rva`, con codice, costanti e posti ciascuno
/// a un multiplo di `page`. `file` (il nome, o l'elenco di `LineMap::listed`) e
/// `src` servono alle posizioni dei trap.
pub fn place(
    object: &Object,
    file: &str,
    src: &str,
    text_rva: usize,
    page: usize,
) -> Result<Placed, String> {
    let symbols = runtime_symbols();
    // Un posto per ogni funzione del runtime, poi quello della tabella dei tipi.
    let slot_count = symbols.len() + 1;
    let const_rva = align(text_rva + object.code.len().max(1), page);

    let mut constants = vec![0; header::WORDS * 8];
    let source = skeleton(src);
    let file_at = append(&mut constants, 1, file.as_bytes());
    let source_at = append(&mut constants, 1, source.as_bytes());
    let types_at = append(&mut constants, 8, &object.types);
    let data_at = append(&mut constants, 16, &object.data);

    let data_rva = align(const_rva + constants.len(), page);

    // Dove finisce un riferimento che sta nel campo di indirizzo `from`.
    let resolve = |r: &Ref, from: usize| -> Result<[u8; 4], String> {
        let target = match &r.target {
            Target::Code(at) => text_rva + at,
            Target::Data(at) => const_rva + data_at + at,
            Target::Slot(name) => {
                let index = symbols
                    .iter()
                    .position(|(n, _)| n == name)
                    .or_else(|| (name == TYPES).then_some(symbols.len()))
                    .ok_or_else(|| format!("symbol {name} missing from the runtime"))?;
                data_rva + 8 * index
            }
        };
        let value = i32::try_from(target as i64 + r.addend - from as i64)
            .map_err(|_| "executable too large")?;
        Ok(value.to_le_bytes())
    };
    let mut text = object.code.clone();
    for r in &object.refs {
        let value = resolve(r, text_rva + r.at)?;
        text.get_mut(r.at..r.at + 4)
            .ok_or("reference outside the code")?
            .copy_from_slice(&value);
    }
    for r in &object.data_refs {
        let value = resolve(r, const_rva + data_at + r.at)?;
        constants
            .get_mut(data_at + r.at..data_at + r.at + 4)
            .ok_or("reference outside the data")?
            .copy_from_slice(&value);
    }

    let words = [
        (0, header::MAGIC),
        (header::ENTRY, (text_rva + object.entry) as u64),
        (header::SLOTS, data_rva as u64),
        (header::SLOT_COUNT, slot_count as u64),
        (header::FILE, (const_rva + file_at) as u64),
        (header::FILE_LEN, file.len() as u64),
        (header::SOURCE, (const_rva + source_at) as u64),
        (header::SOURCE_LEN, source.len() as u64),
        (header::TYPES_AT, (const_rva + types_at) as u64),
        (header::TYPES_LEN, object.types.len() as u64),
        (header::CONSTANTS, const_rva as u64),
    ];
    for (word, value) in words {
        constants[word * 8..word * 8 + 8].copy_from_slice(&value.to_le_bytes());
    }

    Ok(Placed {
        text,
        constants,
        slots: slot_count * 8,
        const_rva,
        data_rva,
    })
}

/// L'eseguibile: il programma base `stub` con il codice di `object`. `file` e `src`
/// servono alle posizioni dei trap.
pub fn link(stub: &[u8], object: &Object, file: &str, src: &str) -> Result<Vec<u8>, String> {
    let pe = Pe::read(stub)?;
    let text_rva = align(pe.end, pe.section_alignment);
    let Placed {
        text,
        constants,
        slots,
        const_rva,
        data_rva,
    } = place(object, file, src, text_rva, pe.section_alignment)?;
    let slots = vec![0; slots];

    let mut out = stub.to_vec();
    let sections = [
        (CODE_SECTION, text_rva, &text, CODE),
        (CONST_SECTION, const_rva, &constants, CONSTANTS),
        (DATA_SECTION, data_rva, &slots, DATA),
    ];
    let mut end = pe.end;
    for (i, (name, rva, bytes, flags)) in sections.into_iter().enumerate() {
        out.resize(align(out.len(), pe.file_alignment), 0);
        let at = out.len();
        out.extend_from_slice(bytes);
        out.resize(align(out.len(), pe.file_alignment), 0);
        let raw = out.len() - at;
        let h = pe.next_header + 40 * i;
        out[h..h + 8].copy_from_slice(name);
        put32(&mut out, h + 8, bytes.len().max(1))?;
        put32(&mut out, h + 12, rva)?;
        put32(&mut out, h + 16, raw)?;
        put32(&mut out, h + 20, at)?;
        put32(&mut out, h + 36, flags)?;
        // SizeOfCode o SizeOfInitializedData.
        let total = pe.optional + if flags == CODE { 4 } else { 8 };
        let value = get32(&out, total) + raw;
        put32(&mut out, total, value)?;
        end = rva + bytes.len().max(1);
    }
    let count = get16(stub, pe.count) + 3;
    out[pe.count..pe.count + 2].copy_from_slice(&(count as u16).to_le_bytes());
    put32(&mut out, pe.optional + 56, align(end, pe.section_alignment))?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diag::LineMap;

    #[test]
    fn the_skeleton_keeps_every_position() {
        let src = "a è € 𝄞\r\n\ttrap(é)\n\n€€ x";
        let (real, masked) = (LineMap::new(src), LineMap::new(&skeleton(src)));
        assert_eq!(skeleton(src).len(), src.len());
        for (at, _) in src.char_indices() {
            assert_eq!(real.line_col(at as u32), masked.line_col(at as u32), "{at}");
        }
    }
}
