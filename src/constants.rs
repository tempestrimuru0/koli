//! Le costanti del codice generato che stanno in memoria: i letterali lunghi e la
//! tabella dei tipi. È l'unico punto del generatore che può mettere nel codice un
//! indirizzo di questo processo, e solo per `koli run`. Un indirizzo messo altrove
//! finirebbe in un eseguibile, dove non vale: lo scopre `tests/exe.rs`, perché due
//! compilazioni dello stesso programma darebbero file diversi.

use std::collections::HashMap;

use cranelift::prelude::*;
use cranelift_module::{DataDescription, DataId, Linkage, Module};

use crate::heap::Desc;
use crate::shared::TYPES;
use crate::strings::{literal, long_tail, small, Str, SMALL};

pub(super) enum Constants {
    /// `koli run`: il codice contiene gli indirizzi, e vive quanto questi blocchi.
    /// L'inlining copia la costante, non la memoria.
    Process {
        blocks: Vec<Box<[u64]>>,
        addresses: HashMap<Vec<u8>, i64>,
        descs: Vec<Desc>,
    },
    /// Un eseguibile: i letterali sono dati del modulo, e la tabella dei tipi un
    /// simbolo che il programma base costruisce all'avvio.
    Module {
        literals: HashMap<Vec<u8>, DataId>,
        types: DataId,
    },
}

impl Constants {
    pub(super) fn process(descs: Vec<Desc>) -> Self {
        Constants::Process {
            blocks: Vec::new(),
            addresses: HashMap::new(),
            descs,
        }
    }

    pub(super) fn module(m: &mut dyn Module) -> Self {
        Constants::Module {
            literals: HashMap::new(),
            types: m
                .declare_data(TYPES, Linkage::Import, false, false)
                .expect("dichiarazione della tabella dei tipi"),
        }
    }

    /// Le parole che rappresentano una stringa letterale.
    pub(super) fn literal(
        &mut self,
        m: &mut dyn Module,
        b: &mut FunctionBuilder,
        bytes: &[u8],
    ) -> [Value; 2] {
        if bytes.len() <= SMALL {
            let Str { word, tail } = small(bytes);
            return [word, tail].map(|w| b.ins().iconst(types::I64, w));
        }
        let word = match self {
            Constants::Process {
                blocks, addresses, ..
            } => {
                let address = *addresses.entry(bytes.to_vec()).or_insert_with(|| {
                    let block = literal(bytes);
                    let address = block.as_ptr() as i64;
                    blocks.push(block);
                    address
                });
                b.ins().iconst(types::I64, address)
            }
            Constants::Module { literals, .. } => {
                let id = *literals
                    .entry(bytes.to_vec())
                    .or_insert_with(|| data(m, bytes));
                let value = m.declare_data_in_func(id, b.func);
                b.ins().symbol_value(types::I64, value)
            }
        };
        [word, b.ins().iconst(types::I64, long_tail(bytes.len()))]
    }

    /// L'indirizzo dei descrittori dei tipi di elemento.
    pub(super) fn types(&mut self, m: &mut dyn Module, b: &mut FunctionBuilder) -> Value {
        match self {
            Constants::Process { descs, .. } => b.ins().iconst(types::I64, descs.as_ptr() as i64),
            Constants::Module { types, .. } => {
                let value = m.declare_data_in_func(*types, b.func);
                b.ins().symbol_value(types::I64, value)
            }
        }
    }
}

/// Il blocco di un letterale come dato del modulo, in sola lettura: è immortale.
fn data(m: &mut dyn Module, bytes: &[u8]) -> DataId {
    let block: Vec<u8> = literal(bytes)
        .iter()
        .flat_map(|w| w.to_le_bytes())
        .collect();
    let mut data = DataDescription::new();
    data.define(block.into_boxed_slice());
    // Come i blocchi del runtime: il codice ne legge i byte a parole.
    data.set_align(16);
    let id = m
        .declare_anonymous_data(false, false)
        .expect("dichiarazione di un letterale");
    m.define_data(id, &data)
        .expect("definizione di un letterale");
    id
}
