use std::path::PathBuf;
use std::process::Command;

fn rattlec_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_rattlec"))
}

#[test]
fn cli_test_filter_subset_zero_match_and_help_e2e() {
    // 1. --help advertises --filter
    let help = Command::new(rattlec_bin())
        .args(["test", "--help"])
        .output()
        .expect("invoke rattlec test --help");
    assert!(help.status.success());
    assert!(
        String::from_utf8_lossy(&help.stdout).contains("--filter <pattern>"),
        "missing --filter in help:\n{}",
        String::from_utf8_lossy(&help.stdout)
    );

    let src_path =
        std::env::temp_dir().join(format!("rattle_cli_filter_{}.rt", std::process::id()));
    let src = r#"#[test]
fn test_alpha_one() {
    assert { 1 + 1 == 2 };
}

#[test]
fn test_alpha_two() {
    assert { 2 + 2 == 4 };
}

#[test]
fn test_beta_only() {
    assert { 3 + 3 == 6 };
}

fn main() {}
"#;
    std::fs::write(&src_path, src).expect("write temp suite");

    for opt in [false, true] {
        // 2. Unfiltered runs all 3
        let mut cmd_all = Command::new(rattlec_bin());
        cmd_all.arg("test").arg(&src_path);
        if opt {
            cmd_all.arg("-O");
        }
        let out_all = cmd_all.output().expect("run unfiltered tests");
        let stdout_all = String::from_utf8_lossy(&out_all.stdout);
        assert!(
            out_all.status.success(),
            "opt={opt}, stderr:\n{}",
            String::from_utf8_lossy(&out_all.stderr)
        );
        assert!(
            stdout_all.contains("running 3 test(s)"),
            "opt={opt}, stdout:\n{stdout_all}"
        );
        assert!(stdout_all.contains("test result: ok. 3 passed; 0 failed"));

        // 3. --filter alpha runs only 2 matching tests
        let mut cmd_sub = Command::new(rattlec_bin());
        cmd_sub
            .arg("test")
            .arg(&src_path)
            .args(["--filter", "alpha"]);
        if opt {
            cmd_sub.arg("-O");
        }
        let out_sub = cmd_sub.output().expect("run filtered tests");
        let stdout_sub = String::from_utf8_lossy(&out_sub.stdout);
        assert!(
            out_sub.status.success(),
            "opt={opt}, stderr:\n{}",
            String::from_utf8_lossy(&out_sub.stderr)
        );
        assert!(
            stdout_sub.contains("running 2 test(s)"),
            "opt={opt}, stdout:\n{stdout_sub}"
        );
        assert!(stdout_sub.contains("test test_alpha_one ... ok"));
        assert!(stdout_sub.contains("test test_alpha_two ... ok"));
        assert!(
            !stdout_sub.contains("test_beta_only"),
            "unexpected beta test:\n{stdout_sub}"
        );
        assert!(stdout_sub.contains("test result: ok. 2 passed; 0 failed"));

        // 4. --filter matching 0 tests exits 0 cleanly with explicit message
        let mut cmd_none = Command::new(rattlec_bin());
        cmd_none
            .arg("test")
            .arg(&src_path)
            .args(["--filter", "no_such_test"]);
        if opt {
            cmd_none.arg("-O");
        }
        let out_none = cmd_none.output().expect("run 0-match filtered tests");
        let stdout_none = String::from_utf8_lossy(&out_none.stdout);
        assert!(
            out_none.status.success(),
            "opt={opt}, stderr:\n{}",
            String::from_utf8_lossy(&out_none.stderr)
        );
        assert!(
            stdout_none.contains("filter 'no_such_test' matched 0 of 3 tests"),
            "opt={opt}, stdout:\n{stdout_none}"
        );
        assert!(stdout_none.contains("test result: ok. 0 passed; 0 failed"));
    }

    // 5. Reject --filter with non-test subcommand and missing value
    let bad_cmd = Command::new(rattlec_bin())
        .arg("check")
        .arg(&src_path)
        .args(["--filter", "alpha"])
        .output()
        .expect("invoke check --filter");
    assert!(!bad_cmd.status.success());

    let missing_val = Command::new(rattlec_bin())
        .args(["test", "--filter"])
        .output()
        .expect("invoke test --filter without value");
    assert!(!missing_val.status.success());

    let _ = std::fs::remove_file(&src_path);
}
