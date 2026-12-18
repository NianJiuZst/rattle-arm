pub mod aarch64;
pub mod linker;
pub mod runtime_c;
pub mod x86_64;

use crate::mir::CfgProgram;
use crate::target::{Arch, Target};

pub fn emit_assembly(cfg: &CfgProgram, target: Target) -> String {
    match target.arch {
        Arch::AArch64 => aarch64::emit(cfg, target),
        Arch::X86_64 => x86_64::emit(cfg, target),
    }
}

pub(crate) fn align16(n: usize) -> usize {
    (n + 15) & !15
}

pub(crate) fn emit_bytes_directive(out: &mut String, bytes: &[u8]) {
    if bytes.is_empty() {
        out.push_str("    .byte 0\n");
        return;
    }
    for chunk in bytes.chunks(16) {
        out.push_str("    .byte ");
        for (i, b) in chunk.iter().enumerate() {
            if i > 0 {
                out.push_str(", ");
            }
            out.push_str(&format!("{b}"));
        }
        out.push('\n');
    }
}
