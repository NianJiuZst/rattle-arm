use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

static NEXT_TMP_ID: AtomicUsize = AtomicUsize::new(0);

fn rattlec_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_rattlec"))
}

fn manifest_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn unique_tmp(name: &str, ext: &str) -> PathBuf {
    let id = NEXT_TMP_ID.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!(
        "rattle_readme_{}_{}_{}.{}",
        std::process::id(),
        id,
        name,
        ext
    ))
}

fn extract_rattle_code_blocks(markdown: &str) -> Vec<(usize, String)> {
    let mut blocks = Vec::new();
    let mut in_block = false;
    let mut start_line = 0usize;
    let mut buf = String::new();

    for (idx, line) in markdown.lines().enumerate() {
        let trimmed = line.trim_start();
        if !in_block {
            if let Some(rest) = trimmed.strip_prefix("```") {
                let lang = rest.trim();
                if matches!(lang, "rust" | "rattle" | "rt") {
                    in_block = true;
                    start_line = idx + 1;
                    buf.clear();
                }
            }
        } else if trimmed.starts_with("```") {
            blocks.push((start_line, buf.clone()));
            in_block = false;
            buf.clear();
        } else {
            buf.push_str(line);
            buf.push('\n');
        }
    }

    assert!(!in_block, "unterminated fenced code block in markdown");
    blocks
}

fn run_rattlec_check(name: &str, source: &str) -> (bool, String, String) {
    let src_path = unique_tmp(name, "rt");
    std::fs::write(&src_path, source).expect("write temp .rt file");
    let out = Command::new(rattlec_bin())
        .arg("check")
        .arg(&src_path)
        .output()
        .expect("invoke rattlec check");
    let _ = std::fs::remove_file(&src_path);
    (
        out.status.success(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

fn run_rattlec_run(name: &str, source: &str, opt: bool) -> (i32, String, String) {
    let src_path = unique_tmp(name, "rt");
    std::fs::write(&src_path, source).expect("write temp .rt file");
    let mut cmd = Command::new(rattlec_bin());
    cmd.arg("run");
    if opt {
        cmd.arg("-O");
    }
    cmd.arg(&src_path);
    let out = cmd.output().expect("invoke rattlec run");
    let _ = std::fs::remove_file(&src_path);
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

#[test]
fn readme_code_examples_verify_and_run_unopt_and_opt() {
    for readme in ["README.md", "README.zh-CN.md"] {
        let path = manifest_dir().join(readme);
        let content = std::fs::read_to_string(&path).expect("read README");
        let blocks = extract_rattle_code_blocks(&content);
        assert!(
            !blocks.is_empty(),
            "expected at least one Rattle code block in {readme}"
        );

        for (idx, (line, code)) in blocks.iter().enumerate() {
            let tag = format!("{}_{idx}_L{line}", readme.replace('.', "_"));
            let (ok, stdout, stderr) = run_rattlec_check(&tag, code);
            assert!(
                ok,
                "{readme}:{line} failed `rattlec check`\nstdout:\n{stdout}\nstderr:\n{stderr}"
            );

            if code.contains("fn main(") {
                let (code_def, out_def, err_def) =
                    run_rattlec_run(&format!("{tag}_def"), code, false);
                assert_eq!(
                    code_def, 0,
                    "{readme}:{line} failed `rattlec run` (default): {err_def}"
                );
                let (code_opt, out_opt, err_opt) =
                    run_rattlec_run(&format!("{tag}_opt"), code, true);
                assert_eq!(
                    code_opt, 0,
                    "{readme}:{line} failed `rattlec run -O`: {err_opt}"
                );
                assert_eq!(
                    out_def, out_opt,
                    "{readme}:{line} output mismatch between default and -O"
                );
            }
        }
    }
}

#[test]
fn grouped_use_imports_fmt_and_rejections() {
    let valid_src = r#"
use std::option::{Option, Result as Res,};
use std::math::{clamp_i64 as clamp, *};
use std::{mem, slice};

fn main() {
    let a = Option::<i64>::Some(clamp(150, 0, 100));
    let b = Res::<i64, i32>::Ok(abs_i64(-7));
    let mut x: i64 = 1;
    let mut y: i64 = 2;
    mem::swap_i64(&mut x, &mut y);
    let data: [i64; 3] = [a.unwrap_or(0), b.unwrap_or(0), x];
    assert_eq_i64(slice::sum_i64(&data), 109);
    assert_eq_i64(y, 1);
    println_i64(slice::sum_i64(&data));
}
"#;

    let (ok, _, stderr) = run_rattlec_check("grouped_use_valid", valid_src);
    assert!(ok, "expected valid grouped use to check: {stderr}");

    for opt in [false, true] {
        let (code, stdout, stderr) = run_rattlec_run("grouped_use_valid", valid_src, opt);
        assert_eq!(code, 0, "opt={opt}, stderr: {stderr}");
        assert_eq!(stdout, "109\n");
    }

    // Formatter preserves grouped use syntax and is idempotent.
    let fmt1 = rattle_arm::fmt::format_source(valid_src).expect("format grouped use");
    assert!(
        fmt1.contains("use std::option::{Option, Result as Res};"),
        "expected grouped use preserved, got:\n{fmt1}"
    );
    assert!(
        fmt1.contains("use std::math::{clamp_i64 as clamp, *};"),
        "expected grouped wildcard use preserved, got:\n{fmt1}"
    );
    assert!(
        fmt1.contains("use std::{mem, slice};"),
        "expected grouped std module use preserved, got:\n{fmt1}"
    );
    let fmt2 = rattle_arm::fmt::format_source(&fmt1).expect("re-format grouped use");
    assert_eq!(fmt1, fmt2, "formatter must be idempotent on grouped use");

    // Invalid grouped use forms must be rejected with clear diagnostics.
    let bad_cases = [
        ("empty_group", "use std::option::{};\nfn main() {}\n"),
        (
            "outer_alias",
            "use std::option::{Option} as Opt;\nfn main() {}\n",
        ),
        (
            "wildcard_alias",
            "use std::option::{* as All};\nfn main() {}\n",
        ),
        (
            "single_wildcard_alias",
            "use std::option::* as All;\nfn main() {}\n",
        ),
        (
            "missing_item",
            "use std::option::{Option, NoSuchItem};\nfn main() {}\n",
        ),
    ];
    for (name, src) in bad_cases {
        let (ok, _, stderr) = run_rattlec_check(name, src);
        assert!(!ok, "expected '{name}' to be rejected, but it succeeded");
        assert!(!stderr.is_empty(), "expected diagnostic for '{name}'");
    }
}
