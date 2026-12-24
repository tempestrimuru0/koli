//! Il file oggetto ELF x86-64 di LLVM tradotto in ciò che `pe` sa collocare, come fa
//! `coff` su Windows: un blocco di codice, un blocco di dati in sola lettura e
//! riferimenti relativi. Delle sezioni si prendono il codice e `.rodata*`. Tutto ciò
//! che qui non è previsto, dati scrivibili, altre rilocazioni o simboli che il
//! programma base non ha, è un errore di compilazione: non deve mai diventare un
//! salto a caso.

use std::collections::HashMap;

use crate::pe::{Object, Ref, Target};
use crate::shared::{runtime_symbols, TYPES};

const MACHINE_X86_64: u16 = 62;
const RELOCATABLE: u16 = 1;
const SYMTAB: u32 = 2;
const RELA: u32 = 4;
const NOBITS: u32 = 8;
const WRITE: u64 = 1;
const ALLOC: u64 = 2;
const EXEC: u64 = 4;
const SYMBOL: usize = 24;
const RELOCATION: usize = 24;
/// `R_X86_64_PC32` e `R_X86_64_PLT32`: le sole che LLVM produce per questo codice.
const PC32: u32 = 2;
const PLT32: u32 = 4;

fn bytes<const N: usize>(b: &[u8], at: usize) -> Result<[u8; N], String> {
    b.get(at..)
        .and_then(|x| x.first_chunk())
        .copied()
        .ok_or_else(truncated)
}

fn u16_at(b: &[u8], at: usize) -> Result<u16, String> {
    bytes(b, at).map(u16::from_le_bytes)
}

fn u32_at(b: &[u8], at: usize) -> Result<u32, String> {
    bytes(b, at).map(u32::from_le_bytes)
}

fn u64_at(b: &[u8], at: usize) -> Result<u64, String> {
    bytes(b, at).map(u64::from_le_bytes)
}

fn size_at(b: &[u8], at: usize) -> Result<usize, String> {
    usize::try_from(u64_at(b, at)?).map_err(|_| truncated())
}

fn truncated() -> String {
    "LLVM produced an incomplete object file".into()
}

/// Dove è finita una sezione tenuta.
#[derive(Clone, Copy)]
enum Place {
    Code(usize),
    Data(usize),
}

struct Section {
    name: String,
    kind: u32,
    /// Posizione e lunghezza nel file.
    at: usize,
    size: usize,
    link: usize,
    info: usize,
    place: Option<Place>,
}

fn name(strings: &[u8], at: usize) -> Result<String, String> {
    let bytes = strings.get(at..).ok_or_else(truncated)?;
    let end = bytes.iter().position(|&b| b == 0).ok_or_else(truncated)?;
    Ok(String::from_utf8_lossy(&bytes[..end]).into_owned())
}

fn contents(b: &[u8], at: usize, size: usize) -> Result<&[u8], String> {
    at.checked_add(size)
        .and_then(|end| b.get(at..end))
        .ok_or_else(truncated)
}

pub(super) fn object(b: &[u8], types: Vec<u8>) -> Result<Object, String> {
    // 64 bit, little-endian, oggetto rilocabile per x86-64.
    if bytes(b, 0)? != *b"\x7fELF\x02\x01"
        || u16_at(b, 16)? != RELOCATABLE
        || u16_at(b, 18)? != MACHINE_X86_64
    {
        return Err("LLVM did not produce an x86-64 object".into());
    }
    let headers = size_at(b, 40)?;
    let header = usize::from(u16_at(b, 58)?);
    let count = usize::from(u16_at(b, 60)?);
    let names = usize::from(u16_at(b, 62)?);
    if count == 0 || names >= count {
        return Err("LLVM produced too many sections".into());
    }
    let h = |i: usize| headers + header * i;
    let strings = contents(b, size_at(b, h(names) + 24)?, size_at(b, h(names) + 32)?)?;

    let mut sections = Vec::with_capacity(count);
    let mut code = Vec::new();
    let mut data = Vec::new();
    for i in 0..count {
        let h = h(i);
        let name = name(strings, u32_at(b, h)? as usize)?;
        let kind = u32_at(b, h + 4)?;
        let flags = u64_at(b, h + 8)?;
        let at = size_at(b, h + 24)?;
        let size = size_at(b, h + 32)?;
        let alignment = size_at(b, h + 48)?.max(1);
        if flags & (ALLOC | WRITE) == ALLOC | WRITE && size != 0 {
            return Err(format!("LLVM produced writable data ({name})"));
        }
        let kept = flags & ALLOC != 0 && kind != NOBITS;
        let place = if kept && flags & EXEC != 0 {
            // `int3` fra una sezione e l'altra, come fanno i linker.
            code.resize(code.len().next_multiple_of(alignment.max(16)), 0xcc);
            let place = Place::Code(code.len());
            code.extend_from_slice(contents(b, at, size)?);
            Some(place)
        } else if kept && (name == ".rodata" || name.starts_with(".rodata.")) {
            // `pe` allinea i dati a 16: di più non si può promettere.
            if alignment > 16 {
                return Err(format!("LLVM asks for data aligned to {alignment}"));
            }
            data.resize(data.len().next_multiple_of(alignment), 0);
            let place = Place::Data(data.len());
            data.extend_from_slice(contents(b, at, size)?);
            Some(place)
        } else {
            None
        };
        sections.push(Section {
            name,
            kind,
            at,
            size,
            link: u32_at(b, h + 40)? as usize,
            info: u32_at(b, h + 44)? as usize,
            place,
        });
    }

    let table = sections
        .iter()
        .position(|s| s.kind == SYMTAB)
        .ok_or("the object file has no symbol table")?;
    let symbols = contents(b, sections[table].at, sections[table].size)?;
    let strings_of = sections.get(sections[table].link).ok_or_else(truncated)?;
    let strings = contents(b, strings_of.at, strings_of.size)?;
    // Nome, sezione (zero per un simbolo di fuori) e posizione nella sezione.
    let symbol = |index: usize| -> Result<(String, usize, usize), String> {
        let at = index * SYMBOL;
        Ok((
            name(strings, u32_at(symbols, at)? as usize)?,
            usize::from(u16_at(symbols, at + 6)?),
            size_at(symbols, at + 8)?,
        ))
    };
    let mut entry = None;
    for i in 0..symbols.len() / SYMBOL {
        let (name, section, value) = symbol(i)?;
        if name == "entry" {
            if let Some(Place::Code(base)) = sections.get(section).and_then(|s| s.place) {
                entry = Some(base + value);
            }
        }
    }

    let known = runtime_symbols();
    // Un trampolino `jmp [posto]` per ogni funzione del runtime chiamata.
    let mut thunks: HashMap<String, usize> = HashMap::new();
    let mut names = Vec::new();
    let mut calls = Vec::new();
    let mut refs = Vec::new();
    let mut data_refs = Vec::new();
    for section in sections.iter().filter(|s| s.kind == RELA) {
        let target = sections.get(section.info).ok_or_else(truncated)?;
        let Some(place) = target.place else {
            continue;
        };
        let entries = contents(b, section.at, section.size)?;
        for k in 0..entries.len() / RELOCATION {
            let at = k * RELOCATION;
            let offset = size_at(entries, at)?;
            let info = u64_at(entries, at + 8)?;
            let addend = u64_at(entries, at + 16)? as i64;
            let kind = info as u32;
            let (mut name, defined, value) = symbol((info >> 32) as usize)?;
            // LLVM scrive `bcmp` per un confronto di sola uguaglianza: fa lo stesso
            // `memcmp`, che il programma base ha.
            if name == "bcmp" && defined == 0 {
                name = "memcmp".into();
            }
            if kind != PC32 && kind != PLT32 {
                return Err(format!(
                    "unsupported relocation of type {kind} to {name} in {}",
                    target.name
                ));
            }
            if offset.checked_add(4).is_none_or(|end| end > target.size) {
                return Err(truncated());
            }
            let mut call = None;
            let to = if defined != 0 {
                match sections.get(defined).and_then(|s| s.place) {
                    Some(Place::Code(base)) => Target::Code(base + value),
                    Some(Place::Data(base)) => Target::Data(base + value),
                    None => return Err(format!("misplaced reference to {name}")),
                }
            } else if name == TYPES {
                Target::Slot(name)
            } else if known.iter().any(|(n, _)| *n == name) {
                let next = names.len();
                let i = *thunks.entry(name.clone()).or_insert(next);
                if i == next {
                    names.push(name);
                }
                // La posizione del trampolino si sa solo alla fine del codice.
                call = Some(i);
                Target::Code(0)
            } else {
                return Err(format!(
                    "LLVM calls {name}, which the base program does not have"
                ));
            };
            let (list, at) = match place {
                Place::Code(base) => (&mut refs, base + offset),
                Place::Data(base) => (&mut data_refs, base + offset),
            };
            if let Some(i) = call {
                calls.push((matches!(place, Place::Data(_)), list.len(), i));
            }
            list.push(Ref {
                at,
                target: to,
                addend,
            });
        }
    }

    // I trampolini vanno in fondo al codice, nell'ordine in cui sono serviti.
    code.resize(code.len().next_multiple_of(16), 0xcc);
    let first = code.len();
    for name in names {
        code.extend_from_slice(&[0xff, 0x25, 0, 0, 0, 0, 0xcc, 0xcc]);
        refs.push(Ref {
            at: code.len() - 6,
            target: Target::Slot(name),
            addend: -4,
        });
    }
    for (in_data, k, i) in calls {
        let list = if in_data { &mut data_refs } else { &mut refs };
        list[k].target = Target::Code(first + 8 * i);
    }
    Ok(Object {
        code,
        data,
        refs,
        data_refs,
        entry: entry.ok_or("the object file has no entry point")?,
        types,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// L'oggetto di ogni programma delle prove si legge tutto: nessuna sezione,
    /// rilocazione o simbolo imprevisto. Serve LLVM.
    #[test]
    fn every_test_program_loads() {
        if cfg!(windows) {
            return;
        }
        let engine = match crate::llvm::for_exe() {
            Ok(e) => e,
            Err(e) => {
                eprintln!("saltato: {e}");
                return;
            }
        };
        let tests = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests");
        let mut files: Vec<_> = ["ok", "trap", "modules", "lib"]
            .iter()
            .flat_map(|d| std::fs::read_dir(tests.join(d)).expect("cartella"))
            .map(|f| f.expect("file").path())
            .filter(|f| f.extension().is_some_and(|e| e == "koli"))
            .collect();
        files.sort();
        assert!(!files.is_empty());
        std::thread::Builder::new()
            .stack_size(crate::STACK)
            .spawn(move || {
                let (mut calls, mut tables) = (0, 0);
                for f in &files {
                    let src = std::fs::read_to_string(f).expect("sorgente");
                    let path = f.to_str().expect("percorso UTF-8");
                    let front = crate::frontend(path, &src, false);
                    let program = front.program.expect("compila");
                    let object = engine
                        .emit(&program, None)
                        .unwrap_or_else(|e| panic!("{}: {e}", f.display()));
                    assert!(object.entry < object.code.len(), "{}", f.display());
                    calls += object
                        .refs
                        .iter()
                        .filter(|r| matches!(r.target, Target::Slot(_)))
                        .count();
                    tables += object.data_refs.len();
                }
                eprintln!(
                    "{} oggetti, {calls} posti del runtime, {tables} voci di tabelle di salto",
                    files.len()
                );
            })
            .expect("thread")
            .join()
            .expect("oggetti");
    }
}
