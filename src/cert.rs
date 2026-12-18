use std::fmt::Write as _;

use crate::target::Target;
use crate::verifier::VerificationReport;

/// Computes a deterministic 64-bit FNV-1a digest of `input` as 16 lowercase hex digits.
pub fn fnv1a64_hex(input: &str) -> String {
    const OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;
    const PRIME: u64 = 0x0000_0100_0000_01b3;

    let mut hash = OFFSET_BASIS;
    for &b in input.as_bytes() {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(PRIME);
    }
    format!("{hash:016x}")
}

/// Renders a standalone JSON verification certificate for a verified Rattle-ARM unit.
pub fn render_certificate_json(
    filename: &str,
    source: &str,
    target: Target,
    report: &VerificationReport,
) -> String {
    let source_hash = fnv1a64_hex(source);
    let trusted_total: usize = report
        .functions
        .iter()
        .map(|f| f.trusted_assumptions.len())
        .sum();
    let ffi_total: usize = report.functions.iter().map(|f| f.ffi_calls.len()).sum();

    let mut out = String::new();
    out.push_str("{\n");
    let _ = writeln!(out, "  \"schema_version\": \"1.0\",");
    let _ = writeln!(out, "  \"compiler\": \"rattlec\",");
    let _ = writeln!(
        out,
        "  \"compiler_version\": \"{}\",",
        escape_json_str(env!("CARGO_PKG_VERSION"))
    );
    let _ = writeln!(out, "  \"file\": \"{}\",", escape_json_str(filename));
    let _ = writeln!(out, "  \"source_fnv1a64\": \"{source_hash}\",");
    let _ = writeln!(
        out,
        "  \"target\": \"{}\",",
        escape_json_str(target.triple())
    );
    out.push_str("  \"verified\": true,\n");
    out.push_str("  \"summary\": {\n");
    let _ = writeln!(
        out,
        "    \"obligations_proved\": {},",
        report.total_obligations_proved
    );
    let _ = writeln!(
        out,
        "    \"bounds_checks_eliminated\": {},",
        report.total_bounds_eliminated
    );
    let _ = writeln!(
        out,
        "    \"div_checks_eliminated\": {},",
        report.total_div_eliminated
    );
    let _ = writeln!(out, "    \"trusted_assumptions_count\": {trusted_total},");
    let _ = writeln!(out, "    \"ffi_calls_count\": {ffi_total}");
    out.push_str("  },\n");

    if report.functions.is_empty() {
        out.push_str("  \"functions\": []\n");
    } else {
        out.push_str("  \"functions\": [\n");
        for (idx, func) in report.functions.iter().enumerate() {
            out.push_str("    {\n");
            let _ = writeln!(out, "      \"name\": \"{}\",", escape_json_str(&func.name));
            let _ = writeln!(out, "      \"total\": {},", func.is_total);
            let _ = writeln!(
                out,
                "      \"obligations_proved\": {},",
                func.obligations_proved
            );
            let _ = writeln!(
                out,
                "      \"bounds_checks_eliminated\": {},",
                func.bounds_checks_eliminated
            );
            let _ = writeln!(
                out,
                "      \"div_checks_eliminated\": {},",
                func.div_checks_eliminated
            );
            if func.trusted_assumptions.is_empty() {
                out.push_str("      \"trusted_assumptions\": [],\n");
            } else {
                out.push_str("      \"trusted_assumptions\": [\n");
                for (aidx, assume) in func.trusted_assumptions.iter().enumerate() {
                    let comma = if aidx + 1 < func.trusted_assumptions.len() {
                        ","
                    } else {
                        ""
                    };
                    let _ = writeln!(out, "        \"{}\"{comma}", escape_json_str(assume));
                }
                out.push_str("      ],\n");
            }
            if func.ffi_calls.is_empty() {
                out.push_str("      \"ffi_calls\": []\n");
            } else {
                out.push_str("      \"ffi_calls\": [\n");
                for (fidx, ffi) in func.ffi_calls.iter().enumerate() {
                    let comma = if fidx + 1 < func.ffi_calls.len() {
                        ","
                    } else {
                        ""
                    };
                    let _ = writeln!(out, "        \"{}\"{comma}", escape_json_str(ffi));
                }
                out.push_str("      ]\n");
            }
            let comma = if idx + 1 < report.functions.len() {
                ","
            } else {
                ""
            };
            let _ = writeln!(out, "    }}{comma}");
        }
        out.push_str("  ]\n");
    }

    out.push_str("}\n");
    out
}

pub(crate) fn escape_json_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0c}' => out.push_str("\\f"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            other => out.push(other),
        }
    }
    out
}
