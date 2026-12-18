pub mod ast;
pub mod cert;
pub mod codegen;
pub mod fmt;
pub mod generics;
pub mod lexer;
pub mod lsp;
pub mod mir;
pub mod module;
pub mod opt;
pub mod parser;
pub mod project;
pub mod solver;
pub mod span;
pub mod stdlib;
pub mod target;
pub mod typeck;
pub mod verifier;

use std::path::{Path, PathBuf};

use crate::mir::{CfgProgram, MirProgram, lower_to_cfg, lower_to_cfg_test_runner_filtered};
use crate::span::{DiagStage, Diagnostic};
use crate::target::Target;
use crate::verifier::{VerificationReport, verify_program};

#[derive(Debug, Clone)]
pub struct CompileOptions {
    pub target: Target,
    pub unproved: bool,
    pub optimize: bool,
    pub base_dir: Option<PathBuf>,
}

impl CompileOptions {
    pub fn new(target: Target) -> Self {
        Self {
            target,
            unproved: false,
            optimize: false,
            base_dir: None,
        }
    }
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
    check_source_with_dir(source, None, unproved)
}

pub fn check_source_with_dir(
    source: &str,
    base_dir: Option<&Path>,
    unproved: bool,
) -> Result<(MirProgram, Option<VerificationReport>), Diagnostic> {
    let (ast, sources) = module::resolve_program_with_sources(source, "<input>", base_dir)?;
    let ast = generics::monomorphize(&ast).map_err(|d| d.resolve_in(&sources))?;
    let mut mir = typeck::check_and_lower(&ast).map_err(|d| d.resolve_in(&sources))?;
    let report = if unproved {
        None
    } else {
        Some(verify_program(&mut mir).map_err(|d| d.resolve_in(&sources))?)
    };
    Ok((mir, report))
}

pub fn compile_source(source: &str, opts: &CompileOptions) -> Result<CompileArtifact, Diagnostic> {
    compile_internal(source, opts, false, None, true)
}

pub fn compile_source_no_main(
    source: &str,
    opts: &CompileOptions,
) -> Result<CompileArtifact, Diagnostic> {
    compile_internal(source, opts, false, None, false)
}

pub fn compile_test_runner(
    source: &str,
    opts: &CompileOptions,
) -> Result<CompileArtifact, Diagnostic> {
    compile_internal(source, opts, true, None, true)
}

pub fn compile_test_runner_filtered(
    source: &str,
    opts: &CompileOptions,
    filter: Option<&str>,
) -> Result<CompileArtifact, Diagnostic> {
    compile_internal(source, opts, true, filter, true)
}

fn compile_internal(
    source: &str,
    opts: &CompileOptions,
    test_mode: bool,
    test_filter: Option<&str>,
    emit_main: bool,
) -> Result<CompileArtifact, Diagnostic> {
    let (mir, report) = check_source_with_dir(source, opts.base_dir.as_deref(), opts.unproved)?;
    let mut cfg = if test_mode {
        lower_to_cfg_test_runner_filtered(&mir, source, test_filter)
    } else {
        lower_to_cfg(&mir, source)
    };
    if !emit_main {
        cfg.main_symbol = None;
    }
    if opts.optimize {
        opt::optimize_cfg(&mut cfg);
    }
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
    assemble_or_link(&artifact, out_path, opts.target, emit_obj_only)?;
    Ok(artifact)
}

pub fn build_object_no_main(
    source: &str,
    out_path: &Path,
    opts: &CompileOptions,
) -> Result<CompileArtifact, Diagnostic> {
    let artifact = compile_source_no_main(source, opts)?;
    assemble_or_link(&artifact, out_path, opts.target, true)?;
    Ok(artifact)
}

pub fn build_test_executable(
    source: &str,
    out_path: &Path,
    opts: &CompileOptions,
) -> Result<CompileArtifact, Diagnostic> {
    build_test_executable_filtered(source, out_path, opts, None)
}

pub fn build_test_executable_filtered(
    source: &str,
    out_path: &Path,
    opts: &CompileOptions,
    filter: Option<&str>,
) -> Result<CompileArtifact, Diagnostic> {
    let artifact = compile_test_runner_filtered(source, opts, filter)?;
    assemble_or_link(&artifact, out_path, opts.target, false)?;
    Ok(artifact)
}

fn assemble_or_link(
    artifact: &CompileArtifact,
    out_path: &Path,
    target: Target,
    emit_obj_only: bool,
) -> Result<(), Diagnostic> {
    let stem = out_path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("rattle_out");
    let pid = std::process::id();
    let asm_path = std::env::temp_dir().join(format!("{stem}_{pid}.s"));
    std::fs::write(&asm_path, &artifact.assembly).map_err(|e| {
        Diagnostic::new(
            DiagStage::Codegen,
            None,
            format!(
                "failed to write temporary assembly '{}': {e}",
                asm_path.display()
            ),
        )
    })?;

    let link_res = if emit_obj_only {
        codegen::linker::assemble_object(&asm_path, out_path, target)
    } else {
        codegen::linker::link_executable(&asm_path, out_path, target)
    };
    let _ = std::fs::remove_file(&asm_path);
    link_res
}
