//! Il modulo Cranelift di `koli build`: raccoglie ciò che il generatore definisce,
//! come il modulo JIT, e lo consegna a `pe` come `Object`. Qui sta tutto ciò che
//! dipende da come Cranelift scrive i suoi riferimenti.

use std::collections::BTreeMap;

use cranelift::codegen::binemit::Reloc;
use cranelift::codegen::control::ControlPlane;
use cranelift::codegen::isa::{OwnedTargetIsa, TargetIsa};
use cranelift::codegen::{ir, Context};
use cranelift_module::{
    DataDescription, DataId, FuncId, Init, Linkage, Module, ModuleDeclarations, ModuleError,
    ModuleReloc, ModuleRelocTarget, ModuleResult,
};

use crate::pe::{Object, Ref, Target};

struct Func {
    alignment: u64,
    code: Vec<u8>,
    relocs: Vec<ModuleReloc>,
}

pub struct Image {
    isa: OwnedTargetIsa,
    declarations: ModuleDeclarations,
    /// Ordinate per identificativo: a parità di sorgente l'eseguibile è lo stesso.
    functions: BTreeMap<FuncId, Func>,
    data: BTreeMap<DataId, (u64, Vec<u8>)>,
}

impl Image {
    pub fn new(isa: OwnedTargetIsa) -> Self {
        Image {
            isa,
            declarations: ModuleDeclarations::default(),
            functions: BTreeMap::new(),
            data: BTreeMap::new(),
        }
    }

    /// I letterali, per il traduttore verso LLVM: (numero, allineamento, byte).
    pub fn literals(&self) -> impl Iterator<Item = (u32, u64, &[u8])> {
        self.data
            .iter()
            .map(|(id, (align, bytes))| (id.as_u32(), *align, bytes.as_slice()))
    }

    /// Dispone funzioni e dati e traduce i riferimenti.
    pub fn object(&self, entry: FuncId, types: Vec<u8>) -> Result<Object, String> {
        let mut code = Vec::new();
        let mut functions = BTreeMap::new();
        for (&id, f) in &self.functions {
            // `int3` fra una funzione e l'altra, come fanno i linker.
            code.resize(
                code.len().next_multiple_of((f.alignment as usize).max(16)),
                0xcc,
            );
            functions.insert(id, code.len());
            code.extend_from_slice(&f.code);
        }
        let mut data = Vec::new();
        let mut objects = BTreeMap::new();
        for (&id, (alignment, bytes)) in &self.data {
            data.resize(data.len().next_multiple_of((*alignment as usize).max(1)), 0);
            objects.insert(id, data.len());
            data.extend_from_slice(bytes);
        }
        let function = |id: FuncId| {
            functions
                .get(&id)
                .copied()
                .ok_or_else(|| format!("funzione {id} non definita"))
        };

        let mut refs = Vec::new();
        for (&id, f) in &self.functions {
            let start = functions[&id];
            for r in &f.relocs {
                let at = start + r.offset as usize;
                let target = match r.name {
                    ModuleRelocTarget::User {
                        namespace: 0,
                        index,
                    } => {
                        let id = FuncId::from_u32(index);
                        let decl = self.declarations.get_function_decl(id);
                        if decl.linkage == Linkage::Import {
                            Target::Slot(decl.linkage_name(id).into_owned())
                        } else {
                            Target::Code(function(id)?)
                        }
                    }
                    ModuleRelocTarget::User {
                        namespace: 1,
                        index,
                    } => {
                        let id = DataId::from_u32(index);
                        let decl = self.declarations.get_data_decl(id);
                        if decl.linkage == Linkage::Import {
                            Target::Slot(decl.linkage_name(id).into_owned())
                        } else {
                            let at = objects
                                .get(&id)
                                .ok_or_else(|| format!("dato {id} non definito"))?;
                            Target::Data(*at)
                        }
                    }
                    ModuleRelocTarget::FunctionOffset(id, offset) => {
                        Target::Code(function(id)? + offset as usize)
                    }
                    ref other => return Err(format!("riferimento non gestito: {other}")),
                };
                // Un import si legge dal suo posto; tutto il resto è vicino.
                match (r.kind, matches!(target, Target::Slot(_))) {
                    (Reloc::X86GOTPCRel4, true)
                    | (Reloc::X86PCRel4 | Reloc::X86CallPCRel4, false) => {}
                    // Con `is_pic` Cranelift passa dalla tabella degli indirizzi anche
                    // per ciò che è suo. Come fanno i linker, `mov reg, [posto]`
                    // diventa `lea reg, [simbolo]`: cambia solo il codice operativo.
                    (Reloc::X86GOTPCRel4, false) if at >= 2 && code[at - 2] == 0x8b => {
                        code[at - 2] = 0x8d;
                    }
                    (kind, _) => return Err(format!("rilocazione non gestita: {kind:?}")),
                }
                refs.push(Ref {
                    at,
                    target,
                    addend: r.addend,
                });
            }
        }
        Ok(Object {
            data_refs: Vec::new(),
            entry: function(entry)?,
            code,
            data,
            refs,
            types,
        })
    }
}

impl Module for Image {
    fn isa(&self) -> &dyn TargetIsa {
        &*self.isa
    }

    fn declarations(&self) -> &ModuleDeclarations {
        &self.declarations
    }

    fn declare_function(
        &mut self,
        name: &str,
        linkage: Linkage,
        signature: &ir::Signature,
    ) -> ModuleResult<FuncId> {
        Ok(self
            .declarations
            .declare_function(name, linkage, signature)?
            .0)
    }

    fn declare_anonymous_function(&mut self, signature: &ir::Signature) -> ModuleResult<FuncId> {
        self.declarations.declare_anonymous_function(signature)
    }

    fn declare_data(
        &mut self,
        name: &str,
        linkage: Linkage,
        writable: bool,
        tls: bool,
    ) -> ModuleResult<DataId> {
        Ok(self
            .declarations
            .declare_data(name, linkage, writable, tls)?
            .0)
    }

    fn declare_anonymous_data(&mut self, writable: bool, tls: bool) -> ModuleResult<DataId> {
        self.declarations.declare_anonymous_data(writable, tls)
    }

    fn define_function_with_control_plane(
        &mut self,
        id: FuncId,
        ctx: &mut Context,
        ctrl_plane: &mut ControlPlane,
    ) -> ModuleResult<()> {
        let alignment = ctx.compile(&*self.isa, ctrl_plane)?.buffer.min_alignment;
        let compiled = ctx.compiled_code().expect("codice compilato");
        let relocs: Vec<ModuleReloc> = compiled
            .buffer
            .relocs()
            .iter()
            .map(|r| ModuleReloc::from_mach_reloc(r, &ctx.func, id))
            .collect();
        self.define_function_bytes(id, u64::from(alignment), compiled.code_buffer(), &relocs)
    }

    fn define_function_bytes(
        &mut self,
        id: FuncId,
        alignment: u64,
        bytes: &[u8],
        relocs: &[ModuleReloc],
    ) -> ModuleResult<()> {
        let func = Func {
            alignment,
            code: bytes.to_vec(),
            relocs: relocs.to_vec(),
        };
        match self.functions.insert(id, func) {
            None => Ok(()),
            Some(_) => Err(ModuleError::DuplicateDefinition(format!("{id}"))),
        }
    }

    fn define_data(&mut self, id: DataId, data: &DataDescription) -> ModuleResult<()> {
        // I soli dati del generatore sono i letterali: byte senza riferimenti.
        assert!(data.function_relocs.is_empty() && data.data_relocs.is_empty());
        let bytes = match &data.init {
            Init::Bytes { contents } => contents.to_vec(),
            Init::Zeros { size } => vec![0; *size],
            Init::Uninitialized => panic!("dato senza contenuto"),
        };
        match self.data.insert(id, (data.align.unwrap_or(1), bytes)) {
            None => Ok(()),
            Some(_) => Err(ModuleError::DuplicateDefinition(format!("{id}"))),
        }
    }
}
