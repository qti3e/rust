//! PTX module implementation for NVPTX targets.
//!
//! PTX outputs text assembly instead of binary object files.

use std::collections::HashMap;
use std::sync::Arc;

use cranelift_codegen::Context;
use cranelift_codegen::ir::{Function, Signature};
use cranelift_codegen::isa::TargetIsa;
use cranelift_control::ControlPlane;
use cranelift_module::{
    DataDescription, DataId, FuncId, Linkage, Module, ModuleDeclarations,
    ModuleError, ModuleResult, ModuleReloc,
};

/// A module that collects PTX text output.
pub struct PtxModule {
    isa: Arc<dyn TargetIsa>,
    declarations: ModuleDeclarations,
    /// Collected PTX text for each function
    ptx_functions: HashMap<FuncId, String>,
    /// Function signatures
    signatures: HashMap<FuncId, Signature>,
    /// Function names
    names: HashMap<FuncId, String>,
}

impl PtxModule {
    /// Create a new PTX module.
    pub fn new(isa: Arc<dyn TargetIsa>) -> Self {
        Self {
            isa,
            declarations: ModuleDeclarations::default(),
            ptx_functions: HashMap::new(),
            signatures: HashMap::new(),
            names: HashMap::new(),
        }
    }

    /// Get the collected PTX output as a string.
    pub fn finish(self) -> String {
        let mut output = String::new();

        // PTX header
        output.push_str(".version 7.0\n");
        output.push_str(".target sm_50\n");
        output.push_str(".address_size 64\n\n");

        // Emit all functions
        for (func_id, ptx_text) in &self.ptx_functions {
            let name = self.names.get(func_id).map(|s| s.as_str()).unwrap_or("unknown");
            let sig = self.signatures.get(func_id);

            // Function declaration
            output.push_str(&format!("// Function: {}\n", name));
            output.push_str(&format!(".visible .entry {} (\n", name));

            // Parameters (simplified - you'd want proper type handling)
            if let Some(sig) = sig {
                for (i, param) in sig.params.iter().enumerate() {
                    let ty_str = match param.value_type.bits() {
                        8 => ".u8",
                        16 => ".u16",
                        32 => ".u32",
                        64 => ".u64",
                        _ => ".b32",
                    };
                    if i > 0 {
                        output.push_str(",\n");
                    }
                    output.push_str(&format!("    .param {} param{}", ty_str, i));
                }
            }
            output.push_str("\n)\n");
            output.push_str("{\n");

            // Function body
            output.push_str(ptx_text);

            output.push_str("}\n\n");
        }

        output
    }
}

impl Module for PtxModule {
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
        signature: &Signature,
    ) -> ModuleResult<FuncId> {
        let (id, _) = self.declarations.declare_function(name, linkage, signature)?;
        self.signatures.insert(id, signature.clone());
        self.names.insert(id, name.to_string());
        Ok(id)
    }

    fn declare_anonymous_function(&mut self, signature: &Signature) -> ModuleResult<FuncId> {
        let id = self.declarations.declare_anonymous_function(signature)?;
        self.signatures.insert(id, signature.clone());
        Ok(id)
    }

    fn declare_data(
        &mut self,
        name: &str,
        linkage: Linkage,
        writable: bool,
        tls: bool,
    ) -> ModuleResult<DataId> {
        let (id, _) = self.declarations.declare_data(name, linkage, writable, tls)?;
        Ok(id)
    }

    fn declare_anonymous_data(&mut self, writable: bool, tls: bool) -> ModuleResult<DataId> {
        self.declarations.declare_anonymous_data(writable, tls)
    }

    fn declare_func_in_func(&mut self, func_id: FuncId, func: &mut Function) -> cranelift_codegen::ir::FuncRef {
        let decl = self.declarations.get_function_decl(func_id);
        let signature = func.import_signature(decl.signature.clone());
        let colocated = false;
        let user_func_name = cranelift_codegen::ir::UserExternalName {
            namespace: 0,
            index: func_id.as_u32(),
        };
        let user_name_ref = func.declare_imported_user_function(user_func_name);
        func.import_function(cranelift_codegen::ir::ExtFuncData {
            name: cranelift_codegen::ir::ExternalName::user(user_name_ref),
            signature,
            colocated,
        })
    }

    fn declare_data_in_func(&self, data_id: DataId, func: &mut Function) -> cranelift_codegen::ir::GlobalValue {
        let decl = self.declarations.get_data_decl(data_id);
        let colocated = false;
        let user_name = cranelift_codegen::ir::UserExternalName {
            namespace: 1,
            index: data_id.as_u32(),
        };
        let user_name_ref = func.declare_imported_user_function(user_name);
        func.create_global_value(cranelift_codegen::ir::GlobalValueData::Symbol {
            name: cranelift_codegen::ir::ExternalName::user(user_name_ref),
            offset: cranelift_codegen::ir::immediates::Imm64::new(0),
            colocated,
            tls: decl.tls,
        })
    }

    fn declare_func_in_data(&self, _func_id: FuncId, _data: &mut DataDescription) -> cranelift_codegen::ir::FuncRef {
        todo!("declare_func_in_data not implemented for PTX")
    }

    fn declare_data_in_data(&self, _data_id: DataId, _data: &mut DataDescription) -> cranelift_codegen::ir::GlobalValue {
        todo!("declare_data_in_data not implemented for PTX")
    }

    fn define_function(&mut self, func_id: FuncId, ctx: &mut Context) -> ModuleResult<()> {
        self.define_function_with_control_plane(func_id, ctx, &mut ControlPlane::default())
    }

    fn define_function_with_control_plane(
        &mut self,
        func_id: FuncId,
        ctx: &mut Context,
        ctrl_plane: &mut ControlPlane,
    ) -> ModuleResult<()> {
        // Compile the function
        let code = ctx
            .compile(self.isa.as_ref(), ctrl_plane)
            .map_err(|e| ModuleError::Compilation(e.inner))?;

        // Get the PTX text from the buffer
        let ptx_bytes = code.code_buffer();
        let ptx_text = String::from_utf8_lossy(ptx_bytes).to_string();

        self.ptx_functions.insert(func_id, ptx_text);
        Ok(())
    }

    fn define_function_bytes(
        &mut self,
        _func_id: FuncId,
        _alignment: u64,
        _bytes: &[u8],
        _relocs: &[ModuleReloc],
    ) -> ModuleResult<()> {
        todo!("define_function_bytes not implemented for PTX")
    }

    fn define_data(&mut self, _data_id: DataId, _data: &DataDescription) -> ModuleResult<()> {
        // For now, ignore data definitions - PTX handles this differently
        Ok(())
    }

}
