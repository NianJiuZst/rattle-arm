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
    let user_unsafe_total: usize = report
        .functions
        .iter()
        .filter(|f| !f.name.starts_with("std::"))
        .map(|f| f.unsafe_blocks)
        .sum();
    let ffi_total: usize = report.functions.iter().map(|f| f.ffi_calls.len()).sum();
    let status = if trusted_total > 0 || user_unsafe_total > 0 {
        "proved_with_assumptions"
    } else {
        "proved"
    };

    let mut out = String::new();
    out.push_str("{\n");
    let _ = writeln!(out, "  \"schema_version\": \"1.1\",");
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
    out.push_str("  \"verification_mode\": \"verified\",\n");
    out.push_str("  \"arithmetic_semantics\": \"wrapping\",\n");
    out.push_str("  \"verified\": true,\n");
    let _ = writeln!(out, "  \"status\": \"{status}\",");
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
    let _ = writeln!(
        out,
        "    \"user_unsafe_blocks_count\": {user_unsafe_total},"
    );
    let _ = writeln!(out, "    \"ffi_calls_count\": {ffi_total}");
    out.push_str("  },\n");

    if report.functions.is_empty() {
        out.push_str("  \"functions\": []\n");
    } else {
        out.push_str("  \"functions\": [\n");
        for (idx, func) in report.functions.iter().enumerate() {
            let fn_has_user_unsafe = !func.name.starts_with("std::") && func.unsafe_blocks > 0;
            let fn_status = if !func.trusted_assumptions.is_empty() || fn_has_user_unsafe {
                "proved_with_assumptions"
            } else {
                "proved"
            };
            out.push_str("    {\n");
            let _ = writeln!(out, "      \"name\": \"{}\",", escape_json_str(&func.name));
            let _ = writeln!(out, "      \"status\": \"{fn_status}\",");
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
            let _ = writeln!(out, "      \"unsafe_blocks\": {},", func.unsafe_blocks);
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

/// Renders a JSON certificate for `--unproved` builds where static proofs were skipped
/// and runtime checks remain enabled.
pub fn render_unproved_certificate_json(filename: &str, source: &str, target: Target) -> String {
    render_non_verified_certificate_json(
        filename,
        source,
        target,
        "unproved",
        "runtime_checked",
        None,
    )
}

/// Renders a JSON certificate when static verification failed (`status: "unprovable"`).
pub fn render_unprovable_certificate_json(
    filename: &str,
    source: &str,
    target: Target,
    error: &str,
) -> String {
    render_non_verified_certificate_json(
        filename,
        source,
        target,
        "verified",
        "unprovable",
        Some(error),
    )
}

fn render_non_verified_certificate_json(
    filename: &str,
    source: &str,
    target: Target,
    verification_mode: &str,
    status: &str,
    error: Option<&str>,
) -> String {
    let source_hash = fnv1a64_hex(source);
    let mut out = String::new();
    out.push_str("{\n");
    let _ = writeln!(out, "  \"schema_version\": \"1.1\",");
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
    let _ = writeln!(out, "  \"verification_mode\": \"{verification_mode}\",");
    out.push_str("  \"arithmetic_semantics\": \"wrapping\",\n");
    out.push_str("  \"verified\": false,\n");
    let _ = writeln!(out, "  \"status\": \"{status}\",");
    if let Some(err) = error {
        let _ = writeln!(out, "  \"error\": \"{}\",", escape_json_str(err));
    }
    out.push_str("  \"summary\": {\n");
    out.push_str("    \"obligations_proved\": 0,\n");
    out.push_str("    \"bounds_checks_eliminated\": 0,\n");
    out.push_str("    \"div_checks_eliminated\": 0,\n");
    out.push_str("    \"trusted_assumptions_count\": 0,\n");
    out.push_str("    \"user_unsafe_blocks_count\": 0,\n");
    out.push_str("    \"ffi_calls_count\": 0\n");
    out.push_str("  },\n");
    out.push_str("  \"functions\": []\n");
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
