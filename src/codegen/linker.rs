use std::path::Path;
use std::process::Command;

use crate::span::{DiagStage, Diagnostic};
use crate::target::{Arch, Os, Target};

pub fn assemble_object(asm_path: &Path, obj_path: &Path, target: Target) -> Result<(), Diagnostic> {
    let mut cmd = base_clang_cmd(target);
    cmd.arg("-c").arg(asm_path).arg("-o").arg(obj_path);
    run_clang(cmd, "failed to assemble object file")
}

pub fn link_executable(asm_path: &Path, out_path: &Path, target: Target) -> Result<(), Diagnostic> {
    let mut cmd = base_clang_cmd(target);
    cmd.arg(asm_path).arg("-o").arg(out_path);
    run_clang(cmd, "failed to link executable")
}

fn base_clang_cmd(target: Target) -> Command {
    let mut cmd = Command::new("clang");
    match target.os {
        Os::MacOs => {
            let arch = match target.arch {
                Arch::AArch64 => "arm64",
                Arch::X86_64 => "x86_64",
            };
            cmd.arg("-arch").arg(arch);
        }
        Os::Linux => {
            if std::env::consts::OS != "linux" || Target::host().ok() != Some(target) {
                cmd.arg(format!("--target={}", target.triple()));
            }
        }
    }
    cmd
}

fn run_clang(mut cmd: Command, context: &str) -> Result<(), Diagnostic> {
    let output = cmd.output().map_err(|e| {
        Diagnostic::new(
            DiagStage::Linker,
            None,
            format!("{context}: could not invoke 'clang': {e}"),
        )
    })?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(Diagnostic::new(
            DiagStage::Linker,
            None,
            format!("{context}:\n{stderr}"),
        ));
    }
    Ok(())
}
