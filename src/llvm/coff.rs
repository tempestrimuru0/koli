//! Il file oggetto COFF x86-64 di LLVM tradotto in ciò che `pe` sa collocare: un
//! blocco di codice, un blocco di dati in sola lettura e riferimenti relativi. Delle
//! sezioni si prendono solo `.text*` e `.rdata*`; quelle per lo svolgimento della
//! pila e per il linker non servono. Tutto ciò che qui non è previsto, dati
//! scrivibili, rilocazioni assolute o simboli che il programma base non ha, è un
//! errore di compilazione: non deve mai diventare un salto a caso.

use std::collections::HashMap;

use crate::pe::{Object, Ref, Target};
use crate::shared::{runtime_symbols, TYPES};

const MACHINE_AMD64: u16 = 0x8664;
const HEADER: usize = 20;
const SECTION: usize = 40;
const SYMBOL: usize = 18;
const RELOCATION: usize = 10;
/// `REL32` e, di seguito, `REL32_1` ... `REL32_5`.
const REL32: u16 = 4;
const REL32_5: u16 = 9;
/// La sezione ha più di 65535 rilocazioni.
const MORE_RELOCATIONS: u32 = 0x0100_0000;
const UNINITIALIZED: u32 = 0x0000_0080;

fn u16_at(b: &[u8], at: usize) -> Result<u16, String> {
    b.get(at..at + 2)
        .map(|x| u16::from_le_bytes(x.try_into().expect("2 byte")))
        .ok_or_else(truncated)
}

fn u32_at(b: &[u8], at: usize) -> Result<u32, String> {
    b.get(at..at + 4)
        .map(|x| u32::from_le_bytes(x.try_into().expect("4 byte")))
        .ok_or_else(truncated)
}

fn truncated() -> String {
    "LLVM ha prodotto un file oggetto incompleto".into()
}

/// Dove è finita una sezione tenuta.
#[derive(Clone, Copy)]
enum Place {
    Code(usize),
    Data(usize),
}

struct Section<'a> {
    name: String,
    bytes: &'a [u8],
    flags: u32,
    relocations: usize,
    count: usize,
    place: Option<Place>,
}

struct Symbol {
    name: String,
    value: u32,
    /// Numero della sezione da 1; zero per un simbolo di fuori.
    section: i16,
}

/// Il nome di 8 byte, o quello nella tabella delle stringhe.
fn name(field: &[u8], strings: &[u8]) -> Result<String, String> {
    let bytes = if field[..4] == [0; 4] {
        let at = u32_at(field, 4)? as usize;
        strings.get(at..).ok_or_else(truncated)?
    } else {
        field
    };
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    Ok(String::from_utf8_lossy(&bytes[..end]).into_owned())
}

pub(super) fn object(b: &[u8], types: Vec<u8>) -> Result<Object, String> {
    if u16_at(b, 0)? != MACHINE_AMD64 {
        return Err("LLVM non ha prodotto un oggetto x86-64".into());
    }
    let section_count = usize::from(u16_at(b, 2)?);
    let symbols_at = u32_at(b, 8)? as usize;
    let symbol_count = u32_at(b, 12)? as usize;
    let strings = b
        .get(symbols_at + SYMBOL * symbol_count..)
        .ok_or_else(truncated)?;

    let mut sections = Vec::with_capacity(section_count);
    let mut code = Vec::new();
    let mut data = Vec::new();
    for i in 0..section_count {
        let h = HEADER + SECTION * i;
        let field = b.get(h..h + 8).ok_or_else(truncated)?;
        let name = name(field, strings)?;
        let size = u32_at(b, h + 16)? as usize;
        let at = u32_at(b, h + 20)? as usize;
        let flags = u32_at(b, h + 36)?;
        let mut relocations = u32_at(b, h + 24)? as usize;
        let mut count = usize::from(u16_at(b, h + 32)?);
        if flags & MORE_RELOCATIONS != 0 {
            count = (u32_at(b, relocations)? as usize).saturating_sub(1);
            relocations += RELOCATION;
        }
        let bytes = if flags & UNINITIALIZED != 0 {
            &b[..0]
        } else {
            b.get(at..at + size).ok_or_else(truncated)?
        };
        let alignment = 1usize << ((flags >> 20 & 0xf).max(1) - 1);
        let is_code = name == ".text" || name.starts_with(".text$");
        let is_data = name == ".rdata" || name.starts_with(".rdata$");
        let writable = name.starts_with(".data") || name.starts_with(".bss");
        if writable && size != 0 {
            return Err(format!("LLVM ha prodotto dati scrivibili ({name})"));
        }
        let place = if is_code {
            // `int3` fra una sezione e l'altra, come fanno i linker.
            code.resize(code.len().next_multiple_of(alignment.max(16)), 0xcc);
            let place = Place::Code(code.len());
            code.extend_from_slice(bytes);
            Some(place)
        } else if is_data {
            // `pe` allinea i dati a 16: di più non si può promettere.
            if alignment > 16 {
                return Err(format!("LLVM chiede dati allineati a {alignment}"));
            }
            data.resize(data.len().next_multiple_of(alignment), 0);
            let place = Place::Data(data.len());
            data.extend_from_slice(bytes);
            Some(place)
        } else {
            None
        };
        sections.push(Section {
            name,
            bytes,
            flags,
            relocations,
            count,
            place,
        });
    }

    let mut symbols: HashMap<usize, Symbol> = HashMap::new();
    let mut entry = None;
    let mut i = 0;
    while i < symbol_count {
        let at = symbols_at + SYMBOL * i;
        let field = b.get(at..at + SYMBOL).ok_or_else(truncated)?;
        let symbol = Symbol {
            name: name(&field[..8], strings)?,
            value: u32_at(field, 8)?,
            section: u16_at(field, 12)? as i16,
        };
        if symbol.name == "entry" && symbol.section > 0 {
            if let Some(Place::Code(base)) = sections[symbol.section as usize - 1].place {
                entry = Some(base + symbol.value as usize);
            }
        }
        symbols.insert(i, symbol);
        i += 1 + usize::from(field[17]);
    }

    let known = runtime_symbols();
    // Un trampolino `jmp [posto]` per ogni funzione del runtime chiamata.
    let mut thunks: HashMap<String, usize> = HashMap::new();
    let mut refs = Vec::new();
    let mut data_refs = Vec::new();
    for section in &sections {
        let Some(place) = section.place else {
            continue;
        };
        debug_assert!(section.flags & UNINITIALIZED == 0 || section.count == 0);
        for k in 0..section.count {
            let at = section.relocations + RELOCATION * k;
            let offset = u32_at(b, at)? as usize;
            let index = u32_at(b, at + 4)? as usize;
            let kind = u16_at(b, at + 8)?;
            let symbol = symbols.get(&index).ok_or_else(truncated)?;
            if !(REL32..=REL32_5).contains(&kind) {
                return Err(format!(
                    "rilocazione di tipo {kind} verso {} in {}: non gestita",
                    symbol.name, section.name
                ));
            }
            let field = u32_at(section.bytes, offset)? as i32;
            // Il riferimento conta dalla fine dell'istruzione: il campo, e gli
            // eventuali byte che lo seguono.
            let addend = i64::from(field) - 4 - i64::from(kind - REL32);
            let target = if symbol.section > 0 {
                let target = sections
                    .get(symbol.section as usize - 1)
                    .and_then(|s| s.place)
                    .ok_or_else(|| format!("riferimento a {} fuori posto", symbol.name))?;
                match target {
                    Place::Code(base) => Target::Code(base + symbol.value as usize),
                    Place::Data(base) => Target::Data(base + symbol.value as usize),
                }
            } else if symbol.name == TYPES {
                Target::Slot(symbol.name.clone())
            } else if known.iter().any(|(n, _)| *n == symbol.name) {
                let next = thunks.len();
                Target::Code(usize::MAX - *thunks.entry(symbol.name.clone()).or_insert(next))
            } else {
                return Err(format!(
                    "LLVM chiama {}, che il programma base non ha",
                    symbol.name
                ));
            };
            match place {
                Place::Code(base) => refs.push(Ref {
                    at: base + offset,
                    target,
                    addend,
                }),
                Place::Data(base) => data_refs.push(Ref {
                    at: base + offset,
                    target,
                    addend,
                }),
            }
        }
    }

    // I trampolini vanno in fondo al codice, nell'ordine in cui sono serviti.
    let mut names: Vec<(String, usize)> = thunks.into_iter().collect();
    names.sort_by_key(|x| x.1);
    let mut at = Vec::with_capacity(names.len());
    code.resize(code.len().next_multiple_of(16), 0xcc);
    for (name, _) in names {
        at.push(code.len());
        code.extend_from_slice(&[0xff, 0x25, 0, 0, 0, 0, 0xcc, 0xcc]);
        refs.push(Ref {
            at: code.len() - 6,
            target: Target::Slot(name),
            addend: -4,
        });
    }
    for r in refs.iter_mut().chain(&mut data_refs) {
        if let Target::Code(x) = r.target {
            if usize::MAX - x < at.len() {
                r.target = Target::Code(at[usize::MAX - x]);
            }
        }
    }
    Ok(Object {
        code,
        data,
        refs,
        data_refs,
        entry: entry.ok_or("manca il punto di ingresso nel file oggetto")?,
        types,
    })
}
