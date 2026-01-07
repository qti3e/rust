//! PTX-specific driver for NVPTX targets.
//!
//! PTX outputs text assembly instead of binary object files.

use std::path::PathBuf;

use rustc_codegen_ssa::{CrateInfo, CompiledModule, ModuleKind};
use rustc_middle::ty::TyCtxt;
use rustc_session::config::OutputType;

use crate::prelude::*;
use crate::ptx_module::PtxModule;

use super::aot::{OngoingCodegen, OngoingModuleCodegen, ModuleCodegenResult};

/// Run PTX codegen for NVPTX targets.
pub(crate) fn run_ptx(tcx: TyCtxt<'_>) -> Box<OngoingCodegen> {
    let target_cpu = match tcx.sess.opts.cg.target_cpu {
        Some(ref name) => name,
        None => tcx.sess.target.cpu.as_ref(),
    }
    .to_owned();

    let cgus = tcx.collect_and_partition_mono_items(()).codegen_units;
    let output_filenames = tcx.output_filenames(());

    let mut modules = vec![];
    let mut all_ptx = String::new();

    for cgu in cgus {
        let cgu_name = cgu.name();

        // Create PTX module
        let isa = crate::build_isa(tcx.sess, false);
        let mut module = PtxModule::new(isa);

        // Codegen functions
        let mono_items = cgu.items_in_deterministic_order(tcx);
        super::predefine_mono_items(tcx, &mut module, &mono_items);

        for (mono_item, _item_data) in mono_items {
            match mono_item {
                rustc_middle::mir::mono::MonoItem::Fn(instance) => {
                    let codegened_function = crate::base::codegen_fn(
                        tcx,
                        cgu_name,
                        None, // No debug context for now
                        &mut crate::debuginfo::TypeDebugContext::default(),
                        Function::new(),
                        &mut module,
                        instance,
                    );

                    // Compile the function
                    let mut ctx = Context::new();
                    ctx.func = codegened_function.func;
                    ctx.want_disasm = true;

                    if let Err(e) = module.define_function(codegened_function.func_id, &mut ctx) {
                        tcx.dcx().fatal(format!("Error compiling function: {:?}", e));
                    }
                }
                rustc_middle::mir::mono::MonoItem::Static(_def_id) => {
                    // Skip statics for now - PTX handles them differently
                }
                rustc_middle::mir::mono::MonoItem::GlobalAsm(_) => {
                    // Skip global asm
                }
            }
        }

        // Get the PTX output
        let ptx_text = module.finish();

        // Write PTX to per-CGU file
        let ptx_path: PathBuf = output_filenames.temp_path_for_cgu(
            OutputType::Object,
            cgu_name.as_str(),
            tcx.sess.invocation_temp.as_deref(),
        ).with_extension("ptx");

        if let Err(e) = std::fs::write(&ptx_path, &ptx_text) {
            tcx.dcx().fatal(format!("Error writing PTX file {:?}: {}", ptx_path, e));
        }

        // Accumulate all PTX for final output
        all_ptx.push_str(&ptx_text);
        all_ptx.push('\n');

        modules.push(OngoingModuleCodegen::Sync(Ok(ModuleCodegenResult {
            module_regular: CompiledModule {
                name: cgu_name.to_string(),
                kind: ModuleKind::Regular,
                object: Some(ptx_path),
                dwarf_object: None,
                bytecode: None,
                assembly: None,
                llvm_ir: None,
                links_from_incr_cache: Vec::new(),
            },
            module_global_asm: None,
            existing_work_product: None,
        })));
    }

    // Write combined PTX to final output location
    let final_ptx_path = output_filenames.path(OutputType::Object).as_path().with_extension("ptx");
    if let Err(e) = std::fs::write(&final_ptx_path, &all_ptx) {
        tcx.dcx().fatal(format!("Error writing final PTX file {:?}: {}", final_ptx_path, e));
    }
    eprintln!("PTX written to: {:?}", final_ptx_path);

    // Also write to assembly output if requested
    if tcx.sess.opts.output_types.contains_key(&OutputType::Assembly) {
        let asm_path = output_filenames.path(OutputType::Assembly).as_path().to_path_buf();
        if let Err(e) = std::fs::write(&asm_path, &all_ptx) {
            tcx.dcx().fatal(format!("Error writing assembly file {:?}: {}", asm_path, e));
        }
        eprintln!("PTX assembly written to: {:?}", asm_path);
    }

    Box::new(OngoingCodegen {
        modules,
        allocator_module: None,
        crate_info: CrateInfo::new(tcx, target_cpu),
        concurrency_limiter: crate::concurrency_limiter::ConcurrencyLimiter::new(0),
    })
}
