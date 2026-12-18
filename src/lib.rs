pub mod ast;
pub mod codegen;
pub mod lexer;
pub mod mir;
pub mod parser;
pub mod solver;
pub mod span;
pub mod target;
pub mod typeck;
pub mod verifier;

use std::path::Path;

use crate::mir::{CfgProgram, MirProgram, lower_to_cfg};
use crate::span::Diagnostic;
use crate::target::Target;
use crate::verifier::{VerificationReport, verify_program};

#[derive(Debug, Clone)]
pub struct CompileOptions {
    pub target: Target,
    pub unproved: bool,
}

#[derive(Debug, Clone)]
pub struct CompileArtifact {
    pub mir: MirProgram,
    pub cfg: CfgProgram,
    pub report: Option<VerificationReport>,
    pub assembly: String,
}

pub fn check_source(
    source: &str,
    unproved: bool,
) -> Result<(MirProgram, Option<VerificationReport>), Diagnostic> {
    let ast = parser::parse(source)?;
    let mut mir = typeck::check_and_lower(&ast)?;
    let report = if unproved {
        None
    } else {
        Some(verify_program(&mut mir)?)
    };
    Ok((mir, report))
}

pub fn compile_source(source: &str, opts: &CompileOptions) -> Result<CompileArtifact, Diagnostic> {
    let (mir, report) = check_source(source, opts.unproved)?;
    let cfg = lower_to_cfg(&mir, source);
    let assembly = codegen::emit_assembly(&cfg, opts.target);
    Ok(CompileArtifact {
        mir,
        cfg,
        report,
        assembly,
    })
}

pub fn build_executable(
    source: &str,
    out_path: &Path,
    opts: &CompileOptions,
    emit_obj_only: bool,
) -> Result<CompileArtifact, Diagnostic> {
    let artifact = compile_source(source, opts)?;

    let stem = out_path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("rattle_out");
    let pid = std::process::id();
    let asm_path = std::env::temp_dir().join(format!("{stem}_{pid}.s"));
    std::fs::write(&asm_path, &artifact.assembly).map_err(|e| {
        Diagnostic::new(
            crate::span::DiagStage::Codegen,
            None,
            format!(
                "failed to write temporary assembly '{}': {e}",
                asm_path.display()
            ),
        )
    })?;

    let link_res = if emit_obj_only {
        codegen::linker::assemble_object(&asm_path, out_path, opts.target)
    } else {
        codegen::linker::link_executable(&asm_path, out_path, opts.target)
    };
    let _ = std::fs::remove_file(&asm_path);
    link_res?;

    Ok(artifact)
}
