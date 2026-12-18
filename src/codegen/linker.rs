use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::codegen::runtime_c::RT_RUNTIME_C;
use crate::span::{DiagStage, Diagnostic};
use crate::target::{Arch, Os, Target};

static RT_TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

struct TempFileGuard(PathBuf);

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn temp_runtime_c_path() -> PathBuf {
    let pid = std::process::id();
    let seq = RT_TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!("rattle_rt_{pid}_{seq}.c"))
}

pub fn assemble_object(asm_path: &Path, obj_path: &Path, target: Target) -> Result<(), Diagnostic> {
    let mut cmd = base_clang_cmd(target);
    if Target::host().ok() != Some(target) {
        cmd.arg("-fintegrated-as");
    }
    cmd.arg("-c").arg(asm_path).arg("-o").arg(obj_path);
    run_clang(cmd, "failed to assemble object file")
}

pub fn link_executable(asm_path: &Path, out_path: &Path, target: Target) -> Result<(), Diagnostic> {
    let rt_c_path = temp_runtime_c_path();
    std::fs::write(&rt_c_path, RT_RUNTIME_C).map_err(|e| {
        Diagnostic::new(
            DiagStage::Linker,
            None,
            format!(
                "failed to write temporary C runtime '{}': {e}",
                rt_c_path.display()
            ),
        )
    })?;
    let _guard = TempFileGuard(rt_c_path.clone());

    let mut cmd = base_clang_cmd(target);
    cmd.arg("-std=c99")
        .arg(asm_path)
        .arg(&rt_c_path)
        .arg("-o")
        .arg(out_path);
    if target.os == Os::Linux {
        cmd.arg("-lm");
    }
    run_clang(cmd, "failed to link executable")
}

fn base_clang_cmd(target: Target) -> Command {
    let mut cmd = Command::new("clang");
    match target.os {
        Os::MacOs if std::env::consts::OS == "macos" => {
            let arch = match target.arch {
                Arch::AArch64 => "arm64",
                Arch::X86_64 => "x86_64",
            };
            cmd.arg("-arch").arg(arch);
        }
        Os::MacOs | Os::Linux => {
            if Target::host().ok() != Some(target) {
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
