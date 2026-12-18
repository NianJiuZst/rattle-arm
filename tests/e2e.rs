use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener as StdTcpListener, TcpStream as StdTcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;

use rattle_arm::target::Target;
use rattle_arm::{CompileOptions, build_executable, compile_source};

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
        "rattle_e2e_{}_{}_{}.{}",
        std::process::id(),
        id,
        name,
        ext
    ))
}

fn run_source_native(name: &str, source: &str, unproved: bool, opt: bool) -> (i32, String, String) {
    let src_path = unique_tmp(name, "rt");
    std::fs::write(&src_path, source).expect("write temp .rt file");
    let mut cmd = Command::new(rattlec_bin());
    cmd.arg("run");
    if unproved {
        cmd.arg("--unproved");
    }
    if opt {
        cmd.arg("-O");
    }
    cmd.arg(&src_path);
    let output = cmd.output().expect("invoke rattlec run");
    let _ = std::fs::remove_file(&src_path);
    (
        output.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

fn check_source_cli(name: &str, source: &str) -> (bool, String, String) {
    let src_path = unique_tmp(name, "rt");
    std::fs::write(&src_path, source).expect("write temp .rt file");
    let output = Command::new(rattlec_bin())
        .arg("check")
        .arg(&src_path)
        .output()
        .expect("invoke rattlec check");
    let _ = std::fs::remove_file(&src_path);
    (
        output.status.success(),
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

fn run_example(rel_path: &str, opt: bool) -> (i32, String, String) {
    let path = manifest_dir().join(rel_path);
    let mut cmd = Command::new(rattlec_bin());
    cmd.arg("run").arg("--verbose");
    if opt {
        cmd.arg("-O");
    }
    cmd.arg(&path);
    let output = cmd.output().expect("invoke rattlec run on example");
    (
        output.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

#[test]
fn examples_verify_and_run_natively_unopt_and_opt() {
    for opt in [false, true] {
        let (code, stdout, stderr) = run_example("examples/vec_at.rt", opt);
        assert_eq!(code, 0, "opt={opt}, stderr: {stderr}");
        assert_eq!(stdout, "view.at(2) = 30\nsafe_pair_sum(1, 4) = 70\n");
        assert!(
            stderr.contains("3 bounds checks eliminated"),
            "stderr: {stderr}"
        );

        let (code, stdout, stderr) = run_example("examples/binary_search.rt", opt);
        assert_eq!(code, 0, "opt={opt}, stderr: {stderr}");
        assert_eq!(stdout, "5\n0\n7\n-1\n");
        assert!(
            stderr.contains("1 bounds checks eliminated"),
            "stderr: {stderr}"
        );
        assert!(
            stderr.contains("1 div-by-zero checks eliminated"),
            "stderr: {stderr}"
        );

        let (code, stdout, stderr) = run_example("examples/stats_slice.rt", opt);
        assert_eq!(code, 0, "opt={opt}, stderr: {stderr}");
        assert_eq!(stdout, "-4\n18\n30\n");

        let (code, stdout, stderr) = run_example("examples/fib_total.rt", opt);
        assert_eq!(code, 0, "opt={opt}, stderr: {stderr}");
        assert_eq!(stdout, "55\n55\ntrue\n");
    }

    // Confirm `-O` genuinely shrinks CFG instruction counts
    let src = std::fs::read_to_string(manifest_dir().join("examples/fib_total.rt")).unwrap();
    let unopt = compile_source(&src, &CompileOptions::new(Target::AARCH64_DARWIN)).unwrap();
    let opt = compile_source(
        &src,
        &CompileOptions {
            target: Target::AARCH64_DARWIN,
            unproved: false,
            optimize: true,
            base_dir: None,
        },
    )
    .unwrap();
    assert!(
        opt.cfg.inst_count() < unopt.cfg.inst_count(),
        "expected optimizer to reduce CFG inst count ({} -> {})",
        unopt.cfg.inst_count(),
        opt.cfg.inst_count()
    );
}

#[test]
fn cross_target_assembly_all_four_targets_and_zero_bounds_checks() {
    let examples = [
        "examples/vec_at.rt",
        "examples/binary_search.rt",
        "examples/stats_slice.rt",
        "examples/fib_total.rt",
    ];

    for rel in examples {
        let path = manifest_dir().join(rel);
        let source = std::fs::read_to_string(&path).expect("read example");
        let base_name = Path::new(rel).file_stem().and_then(|s| s.to_str()).unwrap();

        for target in Target::ALL {
            let obj_path = unique_tmp(&format!("{base_name}_{}", target.triple()), "o");
            let opts = CompileOptions {
                target,
                unproved: false,
                optimize: true,
                base_dir: None,
            };
            let artifact = build_executable(&source, &obj_path, &opts, true).unwrap_or_else(|d| {
                panic!("failed {rel} for {target}:\n{}", d.render(rel, &source))
            });
            assert!(
                obj_path.exists() && std::fs::metadata(&obj_path).unwrap().len() > 0,
                "missing object file for {target}"
            );
            let _ = std::fs::remove_file(&obj_path);

            if rel != "examples/fib_total.rt" {
                assert!(
                    artifact
                        .assembly
                        .contains("[VERIFIED] bounds check eliminated"),
                    "expected eliminated bounds check annotation in {rel} for {target}"
                );
                let user_code_section = artifact
                    .assembly
                    .split(&format!("{}:", target.sym("__rt_write_str")))
                    .next()
                    .unwrap();
                assert!(
                    !user_code_section.contains(&target.sym("__rt_panic_bounds")),
                    "verified {rel} for {target} should not call __rt_panic_bounds in user code"
                );
            }
        }
    }

    if std::env::consts::OS == "macos" {
        let src =
            std::fs::read_to_string(manifest_dir().join("examples/binary_search.rt")).unwrap();
        let exe = unique_tmp("bsearch_x86_64_macos", "bin");
        build_executable(
            &src,
            &exe,
            &CompileOptions {
                target: Target::X86_64_DARWIN,
                unproved: false,
                optimize: true,
                base_dir: None,
            },
            false,
        )
        .expect("link x86_64-apple-darwin executable");
        assert!(exe.exists());
        let _ = std::fs::remove_file(&exe);
    }
}

#[test]
fn multi_file_verified_pkg_test_run_cert_and_four_target_objects() {
    let pkg_dir = manifest_dir().join("examples/verified_pkg");

    // 1. `rattlec test` discovers rattle.toml, verifies all modules + stdlib, runs all #[test] fns natively
    let test_out = Command::new(rattlec_bin())
        .arg("test")
        .arg("--verbose")
        .current_dir(&pkg_dir)
        .output()
        .expect("run rattlec test in verified_pkg");
    let stdout = String::from_utf8_lossy(&test_out.stdout);
    let stderr = String::from_utf8_lossy(&test_out.stderr);
    assert!(
        test_out.status.success(),
        "rattlec test failed:\nstdout:\n{stdout}\nstderr:\n{stderr}"
    );
    assert!(
        stdout.contains("test result: ok. 3 passed; 0 failed"),
        "stdout:\n{stdout}"
    );

    // 2. `rattlec run` discovers rattle.toml and executes main natively
    let run_out = Command::new(rattlec_bin())
        .arg("run")
        .current_dir(&pkg_dir)
        .output()
        .expect("run rattlec run in verified_pkg");
    assert!(
        run_out.status.success(),
        "rattlec run failed: {}",
        String::from_utf8_lossy(&run_out.stderr)
    );
    let run_stdout = String::from_utf8_lossy(&run_out.stdout);
    assert!(
        !run_stdout.is_empty(),
        "expected non-empty output from verified_pkg"
    );

    // 3. `rattlec check --emit-cert` emits valid JSON certificate with stats
    let cert_path = unique_tmp("verified_pkg_cert", "json");
    let chk_out = Command::new(rattlec_bin())
        .arg("check")
        .arg("--emit-cert")
        .arg(&cert_path)
        .current_dir(&pkg_dir)
        .output()
        .expect("run rattlec check --emit-cert");
    assert!(
        chk_out.status.success(),
        "check --emit-cert failed: {}",
        String::from_utf8_lossy(&chk_out.stderr)
    );
    let cert_json = std::fs::read_to_string(&cert_path).expect("read cert json");
    let _ = std::fs::remove_file(&cert_path);
    assert!(cert_json.contains("\"schema_version\": \"1.1\""));
    assert!(cert_json.contains("\"verification_mode\": \"verified\""));
    assert!(cert_json.contains("\"arithmetic_semantics\": \"wrapping\""));
    assert!(cert_json.contains("\"status\": \"proved\""));
    assert!(cert_json.contains("\"verified\": true"));
    assert!(cert_json.contains("\"algo::init_buffer\""));
    assert!(cert_json.contains("\"std::slice::fill_i64\""));

    // 4. Cross-assemble verified_pkg for all 4 targets (ARM64/x86-64 x macOS/Linux)
    let entry = pkg_dir.join("src/main.rt");
    let src = std::fs::read_to_string(&entry).unwrap();
    for target in Target::ALL {
        let obj = unique_tmp(&format!("vpkg_{}", target.triple()), "o");
        build_executable(
            &src,
            &obj,
            &CompileOptions {
                target,
                unproved: false,
                optimize: true,
                base_dir: Some(pkg_dir.join("src")),
            },
            true,
        )
        .unwrap_or_else(|d| {
            panic!(
                "verified_pkg failed for {target}:\n{}",
                d.render("main.rt", &src)
            )
        });
        let _ = std::fs::remove_file(&obj);
    }
}

#[test]
fn scaffold_new_project_test_run_and_fmt_check() {
    let parent = unique_tmp("scaffold_root", "dir");
    std::fs::create_dir_all(&parent).expect("create temp parent");

    let new_out = Command::new(rattlec_bin())
        .arg("new")
        .arg("demo_proj")
        .current_dir(&parent)
        .output()
        .expect("run rattlec new");
    assert!(
        new_out.status.success(),
        "rattlec new failed: {}",
        String::from_utf8_lossy(&new_out.stderr)
    );

    let proj_dir = parent.join("demo_proj");
    assert!(proj_dir.join("rattle.toml").exists());

    // `rattlec fmt --check` passes cleanly on freshly scaffolded files
    let fmt_out = Command::new(rattlec_bin())
        .arg("fmt")
        .arg("--check")
        .current_dir(&proj_dir)
        .output()
        .expect("run rattlec fmt --check");
    assert!(
        fmt_out.status.success(),
        "fmt --check failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&fmt_out.stdout),
        String::from_utf8_lossy(&fmt_out.stderr)
    );

    // `rattlec test` and `rattlec run` both succeed natively
    let test_out = Command::new(rattlec_bin())
        .arg("test")
        .current_dir(&proj_dir)
        .output()
        .expect("run rattlec test on scaffold");
    assert!(
        test_out.status.success(),
        "scaffold test failed: {}",
        String::from_utf8_lossy(&test_out.stderr)
    );
    assert!(String::from_utf8_lossy(&test_out.stdout).contains("test result: ok."));

    let run_out = Command::new(rattlec_bin())
        .arg("run")
        .current_dir(&proj_dir)
        .output()
        .expect("run rattlec run on scaffold");
    assert!(
        run_out.status.success(),
        "scaffold run failed: {}",
        String::from_utf8_lossy(&run_out.stderr)
    );

    let _ = std::fs::remove_dir_all(&parent);
}

#[test]
fn formatter_round_trip_and_idempotency() {
    let messy = "fn   add(x:i64,y:i64)->i64 requires{x>=0&&x+y>=-9223372036854775808&&x+y<=9223372036854775807} ensures{result>=y}{let mut z:i64=x;z+=y;z}\n";
    let formatted1 = rattle_arm::fmt::format_source(messy).expect("format messy");
    let formatted2 = rattle_arm::fmt::format_source(&formatted1).expect("format idempotent");
    assert_eq!(formatted1, formatted2, "formatter must be idempotent");
    let (ok, _, stderr) = check_source_cli("formatted_add", &formatted1);
    assert!(ok, "formatted source failed check: {stderr}");
}

#[test]
fn lsp_stdio_jsonrpc_diagnostics_hover_and_symbols() {
    fn frame(json: &str) -> String {
        format!("Content-Length: {}\r\n\r\n{}", json.len(), json)
    }

    let good_doc = "fn double(x: i64) -> i64 requires { x >= -4611686018427387904 && x <= 4611686018427387903 } ensures { result == x + x } { x + x }";
    let bad_doc = "fn bad(a: &[i64], i: usize) -> i64 { a[i] }";

    let mut reqs = String::new();
    reqs.push_str(&frame(
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"capabilities":{}}}"#,
    ));
    reqs.push_str(&frame(
        r#"{"jsonrpc":"2.0","method":"initialized","params":{}}"#,
    ));
    reqs.push_str(&frame(&format!(
        r#"{{"jsonrpc":"2.0","method":"textDocument/didOpen","params":{{"textDocument":{{"uri":"file:///tmp/test.rt","languageId":"rattle","version":1,"text":"{good_doc}"}}}}}}"#
    )));
    reqs.push_str(&frame(
        r#"{"jsonrpc":"2.0","id":2,"method":"textDocument/documentSymbol","params":{"textDocument":{"uri":"file:///tmp/test.rt"}}}"#,
    ));
    reqs.push_str(&frame(
        r#"{"jsonrpc":"2.0","id":3,"method":"textDocument/hover","params":{"textDocument":{"uri":"file:///tmp/test.rt"},"position":{"line":0,"character":4}}}"#,
    ));
    reqs.push_str(&frame(&format!(
        r#"{{"jsonrpc":"2.0","method":"textDocument/didChange","params":{{"textDocument":{{"uri":"file:///tmp/test.rt","version":2}},"contentChanges":[{{"text":"{bad_doc}"}}]}}}}"#
    )));
    reqs.push_str(&frame(
        r#"{"jsonrpc":"2.0","id":4,"method":"shutdown","params":null}"#,
    ));
    reqs.push_str(&frame(r#"{"jsonrpc":"2.0","method":"exit","params":null}"#));

    let mut child = Command::new(rattlec_bin())
        .arg("lsp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn rattlec lsp");

    child
        .stdin
        .as_mut()
        .unwrap()
        .write_all(reqs.as_bytes())
        .expect("write lsp requests");
    drop(child.stdin.take());

    let output = child.wait_with_output().expect("wait for rattlec lsp");
    assert!(
        output.status.success(),
        "rattlec lsp exited with error: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let resp = String::from_utf8_lossy(&output.stdout);
    assert!(resp.contains("\"hoverProvider\":true"), "resp:\n{resp}");
    assert!(
        resp.contains("\"documentSymbolProvider\":true"),
        "resp:\n{resp}"
    );
    assert!(resp.contains("\"name\":\"double\""), "resp:\n{resp}");
    assert!(resp.contains("\"diagnostics\":[]"), "resp:\n{resp}");
    assert!(
        resp.contains("index out of bounds"),
        "expected verification diagnostic in LSP:\n{resp}"
    );
}

#[test]
fn large_stack_frame_and_many_args_abi_native_and_cross_targets() {
    let source = r#"
struct Triple {
    a: i64,
    b: i64,
    c: i64,
}

#[total]
fn sum10(
    a1: i64, a2: i64, a3: i64, a4: i64, a5: i64,
    a6: i64, a7: i64, a8: i64, a9: i64, a10: i64
) -> i64
    requires {
        a1 >= -1000 && a1 <= 1000 && a2 >= -1000 && a2 <= 1000
            && a3 >= -1000 && a3 <= 1000 && a4 >= -1000 && a4 <= 1000
            && a5 >= -1000 && a5 <= 1000 && a6 >= -1000 && a6 <= 1000
            && a7 >= -1000 && a7 <= 1000 && a8 >= -1000 && a8 <= 1000
            && a9 >= -1000 && a9 <= 1000 && a10 >= -1000 && a10 <= 1000
    }
    ensures { result == a1 + a2 + a3 + a4 + a5 + a6 + a7 + a8 + a9 + a10 }
{
    a1 + a2 + a3 + a4 + a5 + a6 + a7 + a8 + a9 + a10
}

#[total]
fn make_triple_many_args(
    x1: i64, x2: i64, x3: i64, x4: i64, x5: i64,
    x6: i64, x7: i64, x8: i64, x9: i64
) -> Triple {
    Triple {
        a: x1 + x2 + x3,
        b: x4 + x5 + x6,
        c: x7 + x8 + x9,
    }
}

fn main() -> i64 {
    let mut big: [i64; 600] = [0; 600];
    big[0] = 11;
    big[300] = 22;
    big[599] = 33;
    assert { big[0] == 11 && big[300] == 22 && big[599] == 33 };

    let s = sum10(1, 2, 3, 4, 5, 6, 7, 8, 9, 10);
    let t = make_triple_many_args(1, 2, 3, 4, 5, 6, 7, 8, 9);
    println_i64(big[0] + big[300] + big[599]);
    println_i64(s);
    println_i64(t.a);
    println_i64(t.b);
    println_i64(t.c);
    42
}
"#;

    let (code, stdout, stderr) = run_source_native("large_frame_abi", source, false, true);
    assert_eq!(code, 42, "stderr: {stderr}");
    assert_eq!(stdout, "66\n55\n6\n15\n24\n");

    for target in Target::ALL {
        let obj = unique_tmp(&format!("abi_{}", target.triple()), "o");
        build_executable(
            source,
            &obj,
            &CompileOptions {
                target,
                unproved: false,
                optimize: true,
                base_dir: None,
            },
            true,
        )
        .unwrap_or_else(|d| {
            panic!(
                "ABI test failed for {target}:\n{}",
                d.render("abi.rt", source)
            )
        });
        let _ = std::fs::remove_file(&obj);
    }
}

#[test]
fn signed_extremes_bitwise_mut_ref_and_old_contracts() {
    let source = r#"
struct Counter {
    value: i64,
}

impl Counter {
    #[total]
    fn inc(&mut self, delta: i64)
        requires { delta > 0 && self.value <= 9223372036854775807 - delta }
        ensures { self.value == old(self.value) + delta }
    {
        self.value += delta;
    }
}

#[total]
fn add_in_place(x: &mut i64, d: i64)
    requires { d >= 0 && *x <= 9223372036854775807 - d }
    ensures { *x == old(*x) + d }
{
    *x += d;
}

fn main() {
    let mut c = Counter { value: 10 };
    c.inc(5);
    assert { c.value == 15 };

    let mut n: i64 = 100;
    add_in_place(&mut n, 23);
    assert { n == 123 };

    let min_val: i64 = -9223372036854775808;
    println_i64(min_val);
    println_i64(c.value);
    println_i64(n);
    println_i64((0xF0 & 0x3C) | (1 << 8));
    println_i64((-17) / 5);
    println_i64((-17) % 5);
    let u: usize = 1000;
    println_usize(u / 7);
    println_usize(u % 7);
}
"#;

    let (code, stdout, stderr) = run_source_native("extremes_and_old", source, false, true);
    assert_eq!(code, 0, "stderr: {stderr}");
    assert_eq!(
        stdout,
        "-9223372036854775808\n15\n123\n304\n-3\n-2\n142\n6\n"
    );
}

#[test]
fn verifier_rejects_invalid_programs_and_runtime_traps_work() {
    // 1. Out-of-bounds example rejected at compile time
    let fail_bounds =
        std::fs::read_to_string(manifest_dir().join("examples/fail_bounds.rt")).unwrap();
    let (ok, _, stderr) = check_source_cli("fail_bounds", &fail_bounds);
    assert!(!ok, "expected fail_bounds.rt to fail verification");
    assert!(stderr.contains("index out of bounds"), "stderr: {stderr}");

    // 2. Running fail_bounds.rt with --unproved traps safely with exit code 101
    let (code, _, stderr) = run_source_native("fail_bounds_run", &fail_bounds, true, false);
    assert_eq!(
        code, 101,
        "expected bounds panic exit 101, stderr: {stderr}"
    );
    assert!(stderr.contains("index out of bounds"), "stderr: {stderr}");

    // 3. Division by zero rejected statically, traps with exit 102 in --unproved mode
    let div_zero = r#"
fn bad_div(a: i64, b: i64) -> i64 {
    a / b
}
fn main() {
    println_i64(bad_div(10, 0));
}
"#;
    let (ok, _, stderr) = check_source_cli("bad_div", div_zero);
    assert!(!ok);
    assert!(
        stderr.contains("division or remainder by zero"),
        "stderr: {stderr}"
    );
    let (code, _, stderr) = run_source_native("bad_div_run", div_zero, true, false);
    assert_eq!(
        code, 102,
        "expected divzero panic exit 102, stderr: {stderr}"
    );
    assert!(stderr.contains("division by zero"), "stderr: {stderr}");

    // 4. Failing runtime assertion traps with exit code 103
    let bad_rt_assert = r#"
fn main() {
    assert_eq_i64(2 + 2, 5);
}
"#;
    let (code, _, stderr) = run_source_native("bad_rt_assert", bad_rt_assert, false, true);
    assert_eq!(
        code, 103,
        "expected assertion failure exit 103, stderr: {stderr}"
    );
    assert!(
        stderr.contains("rattle assertion failed"),
        "stderr: {stderr}"
    );

    // 5. Non-exhaustive enum match rejected
    let bad_match = r#"
enum Color { Red, Green, Blue }
fn code(c: Color) -> i64 {
    match c {
        Color::Red => 1,
        Color::Green => 2,
    }
}
"#;
    let (ok, _, stderr) = check_source_cli("bad_match", bad_match);
    assert!(!ok);
    assert!(stderr.contains("non-exhaustive match"), "stderr: {stderr}");

    // 6. Violated postcondition, precondition, #[total], unsafe assume, borrow aliasing
    let cases = [
        (
            "bad_ensures",
            "fn f(x: i64) -> i64 ensures { result > x } { x - 1 }",
            "postcondition",
        ),
        (
            "bad_call",
            "fn p(x: i64) -> i64 requires { x > 0 } { x }\nfn main() { let _v = p(0); }",
            "precondition",
        ),
        (
            "bad_rec",
            "#[total]\nfn inf(n: i64) -> i64 requires { n >= 0 } decreases { n } { inf(n + 1) }",
            "does not strictly decrease",
        ),
        (
            "bad_assume",
            "fn cheat(x: i64) -> i64 { assume { x > 0 }; x }",
            "only allowed inside an 'unsafe",
        ),
        (
            "bad_alias",
            "fn sw(a: &mut i64, b: &mut i64) { *a = *b; }\nfn main() { let mut x: i64 = 1; sw(&mut x, &mut x); }",
            "borrow conflict",
        ),
    ];
    for (name, src, needle) in cases {
        let (ok, _, stderr) = check_source_cli(name, src);
        assert!(!ok, "expected {name} to fail");
        assert!(stderr.contains(needle), "{name} stderr: {stderr}");
    }
}

#[test]
fn soundness_and_control_flow_regressions() {
    // 1. Negative i64 -> usize cast must fail verification
    let neg_cast = r#"
fn bad_cast(arr: &[i64]) -> i64
    requires { len(arr) > 0 }
{
    let neg: i64 = -1;
    let u: usize = neg as usize;
    arr[u]
}
"#;
    let (ok, _, stderr) = check_source_cli("neg_cast", neg_cast);
    assert!(!ok);
    assert!(stderr.contains("non-negative"), "stderr: {stderr}");

    // 2. `&mut s.field` must havoc field and propagate ensures
    let mut_field_stale = r#"
struct BoxVal { v: i64 }
fn bump(x: &mut i64) ensures { *x == old(*x) + 1 } { *x += 1; }
fn bad_stale_field() {
    let mut b = BoxVal { v: 10 };
    bump(&mut b.v);
    assert { b.v == 10 };
}
"#;
    let (ok, _, _) = check_source_cli("mut_field_stale", mut_field_stale);
    assert!(!ok);

    // 3. `forall` quantifier verification & caller instantiation + `for` + `continue` + `break`
    let quant_and_loops = r#"
use std::slice::fill_i64;
use std::mem::swap_i64;

#[total]
fn sum_evens(arr: &[i64]) -> i64 {
    let mut acc: i64 = 0;
    for i in 0..len(arr) {
        if arr[i] % 2 != 0 {
            continue;
        }
        acc += arr[i];
    }
    acc
}

fn main() {
    let mut buf: [i64; 5] = [0; 5];
    fill_i64(&mut buf, 8);
    assert { buf[0] == 8 && buf[4] == 8 };

    let mut x: i64 = 10;
    let mut y: i64 = 25;
    swap_i64(&mut x, &mut y);
    assert { x == 25 && y == 10 };

    let nums: [i64; 6] = [1, 2, 3, 4, 5, 6];
    let ev = sum_evens(&nums);
    println_i64(buf[2]);
    println_i64(x);
    println_i64(y);
    println_i64(ev);
}
"#;
    let (code, stdout, stderr) = run_source_native("quant_and_loops", quant_and_loops, false, true);
    assert_eq!(code, 0, "stderr: {stderr}");
    assert_eq!(stdout, "8\n25\n10\n12\n");

    // 4. Nested `&mut` call in loop must havoc variable
    let loop_nested_mut = r#"
fn step(x: &mut i64) -> i64 { *x += 1; *x }
fn bad_loop_mut() {
    let mut x: i64 = 0;
    for _i in 0..3 {
        let _y = step(&mut x) + 1;
    }
    assert { x == 0 };
}
"#;
    let (ok, _, _) = check_source_cli("loop_nested_mut", loop_nested_mut);
    assert!(!ok);

    // 5. Unsafe assume audit + emit-mir
    let trusted = r#"
fn trusted_div(a: i64, b: i64) -> i64 {
    unsafe { assume { b != 0 }; }
    a / b
}
fn main() { println_i64(trusted_div(84, 2)); }
"#;
    let (ok, stdout, stderr) = check_source_cli("unsafe_audit", trusted);
    assert!(ok, "stderr: {stderr}");
    assert!(stdout.contains("trusted assumption (unsafe): b != 0"));
    let (code, run_out, run_err) = run_source_native("unsafe_audit_run", trusted, false, true);
    assert_eq!(code, 0, "stderr: {run_err}");
    assert_eq!(run_out, "42\n");
}

fn build_native_exe(name: &str, source: &str, opt: bool) -> PathBuf {
    let exe = unique_tmp(name, "bin");
    let target = Target::host().expect("host target");
    build_executable(
        source,
        &exe,
        &CompileOptions {
            target,
            unproved: false,
            optimize: opt,
            base_dir: None,
        },
        false,
    )
    .unwrap_or_else(|d| panic!("failed to build {name}:\n{}", d.render(name, source)));
    exe
}

fn assemble_all_four_targets(name: &str, source: &str) {
    for target in Target::ALL {
        let obj = unique_tmp(&format!("{name}_{}", target.triple()), "o");
        build_executable(
            source,
            &obj,
            &CompileOptions {
                target,
                unproved: false,
                optimize: true,
                base_dir: None,
            },
            true,
        )
        .unwrap_or_else(|d| {
            panic!(
                "cross-target assembly failed for {name} on {target}:\n{}",
                d.render(name, source)
            )
        });
        assert!(
            obj.exists() && std::fs::metadata(&obj).unwrap().len() > 0,
            "missing object file for {name} on {target}"
        );
        let _ = std::fs::remove_file(&obj);
    }
}

#[test]
fn generics_monomorphization_structs_enums_and_nested_vec() {
    let source = r#"
use std::option::Option;
use std::option::Result;
use std::vec::Vec;

struct Pair<A, B> {
    first: A,
    second: B,
}

impl<A, B> Pair<A, B> {
    #[total]
    fn new(first: A, second: B) -> Pair<A, B> {
        Pair::<A, B> { first: first, second: second }
    }

    #[total]
    fn swap(&self) -> Pair<B, A> {
        Pair::<B, A> { first: self.second, second: self.first }
    }
}

fn identity<T>(x: T) -> T {
    x
}

fn pick_first<T>(a: T, _b: T) -> T {
    a
}

fn parse_pos(x: i64) -> Result<i64, i32> {
    if x > 0 {
        Result::<i64, i32>::Ok(x * 2)
    } else {
        Result::<i64, i32>::Err(-1)
    }
}

fn main() {
    let a = identity::<i64>(11);
    let b = identity::<f64>(2.5);
    let c = pick_first::<i64>(a, 99);
    let p = Pair::<i64, f64>::new(c, b);
    let sp = p.swap();
    println_i64(p.first);
    println_f64(p.second);
    println_f64(sp.first);
    println_i64(sp.second);

    let ok_res = parse_pos(7);
    let err_res = parse_pos(-3);
    assert_eq_bool(ok_res.is_ok(), true);
    assert_eq_bool(ok_res.is_err(), false);
    assert_eq_bool(err_res.is_ok(), false);
    assert_eq_bool(err_res.is_err(), true);
    println_i64(ok_res.unwrap_or(-1));
    println_i64(err_res.unwrap_or(-9));

    let none_i: Option<i64> = Option::<i64>::None;
    let some_i: Option<i64> = Option::<i64>::Some(55);
    assert_eq_bool(none_i.is_none(), true);
    assert_eq_bool(some_i.is_some(), true);
    println_i64(none_i.unwrap_or(0));
    println_i64(some_i.unwrap_or(0));

    let mut nested = Vec::<Option<i64>>::new();
    nested.push(Option::<i64>::Some(10));
    nested.push(Option::<i64>::None);
    nested.push(Option::<i64>::Some(30));
    assert_eq_usize(nested.len(), 3);
    let n = nested.len();
    let mut i: usize = 0;
    while i < n {
        let item = nested.at(i);
        println_i64(item.unwrap_or(-1));
        i += 1;
    }
    // Verify `unsafe { heap_write::<Option<i64>>(ptr, 0, Option::None); }` infers Option arg
    let raw_p = unsafe { heap_alloc::<Option<i64>>(2) };
    unsafe { heap_write::<Option<i64>>(raw_p, 0, Option::None); };
    unsafe { heap_write::<Option<i64>>(raw_p, 1, Option::Some(7)); };
    let r0 = unsafe { heap_read::<Option<i64>>(raw_p, 0) };
    let r1 = unsafe { heap_read::<Option<i64>>(raw_p, 1) };
    assert_eq_i64(r0.unwrap_or(-5), -5);
    assert_eq_i64(r1.unwrap_or(-5), 7);
    unsafe { heap_free::<Option<i64>>(raw_p); };

    nested.free();
}
"#;
    for opt in [false, true] {
        let (code, stdout, stderr) = run_source_native("generics_mono", source, false, opt);
        assert_eq!(code, 0, "opt={opt}, stderr: {stderr}");
        assert_eq!(stdout, "11\n2.5\n2.5\n11\n14\n-9\n0\n55\n10\n-1\n30\n");
    }
    assemble_all_four_targets("generics_mono", source);
}

#[test]
fn numeric_widths_and_ieee754_f64_runtime_and_verifier() {
    let source = r#"
fn idx_by_u8(tbl: &[i64], b: u8) -> i64
    requires { len(tbl) == 256 }
{
    tbl[b as usize]
}

fn check_width_bounds(a: u8, b: u32, c: i32) {
    assert { a >= 0 && a <= 255 };
    assert { b >= 0 && b <= 4294967295 };
    assert { c >= -2147483648 && c <= 2147483647 };
}

fn main() {
    // Narrow integer widths & wrap/sign-extension
    let mut tbl: [i64; 256] = [0; 256];
    tbl[255] = 77;
    let b1: u8 = 200;
    let b2: u8 = 100;
    let wrapped_u8: u8 = b1 + b2;
    assert_eq_i64(wrapped_u8 as i64, 44);
    println_i64(idx_by_u8(&tbl, 255));
    println_i64(wrapped_u8 as i64);

    let s32: i32 = -12345;
    let u32_hi: u32 = 4294967295;
    check_width_bounds(b1, u32_hi, s32);
    let s32_ext: i64 = s32 as i64;
    let u32_ext: i64 = u32_hi as i64;
    println_i64(s32_ext);
    println_i64(u32_ext);

    let big_i64: i64 = 300;
    let trunc_u8: u8 = big_i64 as u8;
    println_i64(trunc_u8 as i64);

    let neg_one_i64: i64 = -1;
    let as_i32: i32 = neg_one_i64 as i32;
    println_i64(as_i32 as i64);

    // IEEE-754 f64 arithmetic, compound assign, unary neg, comparisons & casts
    let mut x: f64 = 1.5;
    x += 2.25;
    let y: f64 = 0.5;
    assert_approx_f64(x + y, 4.25, 0.000001);
    assert_approx_f64(x - y, 3.25, 0.000001);
    assert_approx_f64(x * y, 1.875, 0.000001);
    assert_approx_f64(x / y, 7.5, 0.000001);
    assert_approx_f64(-x, -3.75, 0.000001);
    assert_eq_bool(x == 3.75, true);
    assert_eq_bool(x != 2.0, true);
    assert_eq_bool(y < x, true);
    assert_eq_bool(y <= 0.5, true);
    assert_eq_bool(x > y, true);
    assert_eq_bool(x >= 3.75, true);

    // IEEE-754 NaN must NOT trap on 0.0 / 0.0 and must behave unordered
    let z: f64 = 0.0;
    let nan: f64 = z / z;
    assert_eq_bool(nan == nan, false);
    assert_eq_bool(nan != nan, true);
    assert_eq_bool(nan < 1.0, false);
    assert_eq_bool(nan <= 1.0, false);
    assert_eq_bool(nan > 1.0, false);
    assert_eq_bool(nan >= 1.0, false);

    // Casts int <-> f64 (including unsigned usize -> f64 and negative i64 -> f64 -> i64)
    let neg: i64 = -42;
    let neg_f: f64 = neg as f64;
    let back_i: i64 = neg_f as i64;
    assert_approx_f64(neg_f, -42.0, 0.000001);
    assert_eq_i64(back_i, -42);

    let big_u: usize = 1000000;
    let big_uf: f64 = big_u as f64;
    let big_u_back: usize = big_uf as usize;
    assert_eq_usize(big_u_back, 1000000);

    println_f64(x / y);
    println_f64(-y);
}
"#;
    for opt in [false, true] {
        let (code, stdout, stderr) = run_source_native("widths_and_f64", source, false, opt);
        assert_eq!(code, 0, "opt={opt}, stderr: {stderr}");
        assert_eq!(stdout, "77\n44\n-12345\n4294967295\n44\n-1\n7.5\n-0.5\n");
    }

    // assert_approx_f64 traps with exit 103 when outside epsilon
    let bad_approx = r#"
fn main() {
    assert_approx_f64(1.0, 2.0, 0.001);
}
"#;
    let (code, _, stderr) = run_source_native("bad_approx_f64", bad_approx, false, true);
    assert_eq!(code, 103, "expected assert trap exit 103, stderr: {stderr}");

    // Verifier rejects negative i32 -> usize / u8 casts and catches u8 width invariant
    let bad_i32_to_usize = r#"
fn bad(x: i32) -> usize {
    x as usize
}
"#;
    let (ok, _, stderr) = check_source_cli("bad_i32_to_usize", bad_i32_to_usize);
    assert!(!ok, "expected negative-capable i32 -> usize cast to fail");
    assert!(stderr.contains("non-negative"), "stderr: {stderr}");

    let bad_u8_assert = r#"
fn bad_u8(x: u8) {
    assert { x < 200 };
}
"#;
    let (ok, _, _) = check_source_cli("bad_u8_assert", bad_u8_assert);
    assert!(!ok, "expected unproved u8 < 200 assertion to fail");

    let bad_i32_assert = r#"
fn bad_i32(x: i32) {
    assert { x >= 0 };
}
"#;
    let (ok, _, _) = check_source_cli("bad_i32_assert", bad_i32_assert);
    assert!(!ok, "expected unproved i32 >= 0 assertion to fail");

    // Distinct conditional f64 values must not collide on a single symbolic term
    let distinct_f64_ite = r#"
fn bad_f64_merge(c1: bool, c2: bool) {
    let a: f64 = if c1 { 1.0 } else { 2.0 };
    let b: f64 = if c2 { 3.0 } else { 4.0 };
    assert { a == b };
}
"#;
    let (ok, _, _) = check_source_cli("distinct_f64_ite", distinct_f64_ite);
    assert!(
        !ok,
        "expected distinct merged f64 values not to compare equal"
    );

    // i32::MIN / -1 wraps to i32::MIN in verifier and matches NarrowInt(32, true)
    let i32_div_wrap = r#"
fn check_i32_div_wrap() {
    let m: i32 = -2147483648;
    let neg1: i32 = -1;
    let q: i32 = m / neg1;
    assert { q == -2147483648 };
}
fn main() { check_i32_div_wrap(); }
"#;
    let (code, _, stderr) = run_source_native("i32_div_wrap", i32_div_wrap, false, true);
    assert_eq!(code, 0, "stderr: {stderr}");

    assemble_all_four_targets("widths_and_f64", source);
}

#[test]
fn heap_containers_vec_string_hashmap_and_strmap() {
    let source = r#"
use std::option::Option;
use std::vec::Vec;
use std::string::String;
use std::map::HashMapI64;
use std::map::StrMap;

fn main() {
    // 1. Vec<i64>: push beyond initial capacity (8), set, at, pop, clear, free
    let mut v = Vec::<i64>::with_capacity(2);
    assert_eq_bool(v.is_empty(), true);
    let mut i: i64 = 0;
    while i < 25 {
        v.push(i * 10);
        i += 1;
    }
    assert_eq_usize(v.len(), 25);
    assert_eq_bool(v.cap() >= 25, true);
    if 5 < v.len() {
        v.set(5, 555);
        assert_eq_i64(v.at(5), 555);
    } else {
        runtime_assert(false);
    }
    let last = v.pop();
    assert_eq_i64(last.unwrap_or(-1), 240);
    assert_eq_usize(v.len(), 24);
    v.clear();
    assert_eq_bool(v.is_empty(), true);
    let empty_pop = v.pop();
    assert_eq_bool(empty_pop.is_none(), true);
    v.free();

    // Packed heap element widths: Vec<u8>, Vec<i32>, Vec<u32>
    let mut vb = Vec::<u8>::new();
    vb.push(0);
    vb.push(127);
    vb.push(255);
    if 2 < vb.len() {
        assert_eq_i64(vb.at(0) as i64, 0);
        assert_eq_i64(vb.at(1) as i64, 127);
        assert_eq_i64(vb.at(2) as i64, 255);
    }
    vb.free();

    let mut vi32 = Vec::<i32>::new();
    vi32.push(-2147483648);
    vi32.push(-1);
    vi32.push(2147483647);
    if 2 < vi32.len() {
        assert_eq_i64(vi32.at(0) as i64, -2147483648);
        assert_eq_i64(vi32.at(1) as i64, -1);
        assert_eq_i64(vi32.at(2) as i64, 2147483647);
    }
    vi32.free();

    let mut vu32 = Vec::<u32>::new();
    vu32.push(0);
    vu32.push(4294967295);
    if 1 < vu32.len() {
        assert_eq_i64(vu32.at(0) as i64, 0);
        assert_eq_i64(vu32.at(1) as i64, 4294967295);
    }
    vu32.free();

    // 2. String: from_str, push_str, push_byte, push_i64 (including i64::MIN), eq_str, byte_at, free
    let mut s = String::from_str("val=");
    s.push_i64(42);
    s.push_byte(44); // ','
    s.push_str("min=");
    s.push_i64(-9223372036854775808);
    assert_eq_bool(s.eq_str("val=42,min=-9223372036854775808"), true);
    assert_eq_bool(s.eq_str("val=42"), false);
    if 0 < s.len() {
        assert_eq_i64(s.byte_at(0) as i64, 118); // 'v'
    }
    println_str(s.as_str());
    s.free();

    // 3. HashMapI64<i64>: extreme keys, overwrite, remove, tombstone reuse, rehash
    let mut imap = HashMapI64::<i64>::new();
    assert_eq_bool(imap.is_empty(), true);
    imap.insert(-9223372036854775808, 1);
    imap.insert(9223372036854775807, 2);
    imap.insert(0, 3);
    imap.insert(-1, 4);
    imap.insert(0, 30); // overwrite
    assert_eq_usize(imap.len(), 4);
    assert_eq_bool(imap.contains(-9223372036854775808), true);
    let g0 = imap.get(0);
    assert_eq_i64(g0.unwrap_or(-1), 30);
    assert_eq_bool(imap.remove(-1), true);
    assert_eq_bool(imap.remove(-1), false);
    assert_eq_bool(imap.contains(-1), false);
    assert_eq_usize(imap.len(), 3);
    // Trigger multiple resizes
    let mut k: i64 = 1;
    while k <= 40 {
        imap.insert(k, k * k);
        k += 1;
    }
    assert_eq_usize(imap.len(), 43);
    let g_min = imap.get(-9223372036854775808);
    let g_max = imap.get(9223372036854775807);
    let g_37 = imap.get(37);
    assert_eq_i64(g_min.unwrap_or(0), 1);
    assert_eq_i64(g_max.unwrap_or(0), 2);
    assert_eq_i64(g_37.unwrap_or(0), 1369);
    imap.free();

    // 4. StrMap<i32>: empty key, overwrite, remove, reinsert, resize
    let mut smap = StrMap::<i32>::new();
    smap.insert("", 7);
    smap.insert("alpha", 10);
    smap.insert("beta", -20);
    smap.insert("alpha", 100);
    assert_eq_usize(smap.len(), 3);
    assert_eq_bool(smap.contains(""), true);
    let ga = smap.get("alpha");
    let gb = smap.get("beta");
    let ge = smap.get("");
    assert_eq_i64(ga.unwrap_or(0) as i64, 100);
    assert_eq_i64(gb.unwrap_or(0) as i64, -20);
    assert_eq_i64(ge.unwrap_or(0) as i64, 7);
    assert_eq_bool(smap.remove("beta"), true);
    assert_eq_bool(smap.contains("beta"), false);
    smap.insert("beta", 200);
    let gb2 = smap.get("beta");
    assert_eq_i64(gb2.unwrap_or(0) as i64, 200);
    assert_eq_usize(smap.len(), 3);

    // Resize StrMap past 16
    let mut j: i64 = 0;
    while j < 25 {
        let mut ks = String::from_str("key_");
        ks.push_i64(j);
        smap.insert(ks.as_str(), j as i32);
        ks.free();
        j += 1;
    }
    assert_eq_usize(smap.len(), 28);
    let gk24 = smap.get("key_24");
    assert_eq_i64(gk24.unwrap_or(-1) as i64, 24);
    smap.free();

    println_str("containers ok");
}
"#;
    for opt in [false, true] {
        let (code, stdout, stderr) = run_source_native("heap_containers", source, false, opt);
        assert_eq!(code, 0, "opt={opt}, stderr: {stderr}");
        assert_eq!(stdout, "val=42,min=-9223372036854775808\ncontainers ok\n");
    }

    // Verifier must reject unproved bounds on Vec::at and String::byte_at
    let bad_vec_at = r#"
use std::vec::Vec;
fn main() {
    let v = Vec::<i64>::new();
    let _x = v.at(0);
}
"#;
    let (ok, _, stderr) = check_source_cli("bad_vec_at", bad_vec_at);
    assert!(!ok, "expected unproved Vec::at(0) to fail verification");
    assert!(stderr.contains("requires"), "stderr: {stderr}");

    let bad_str_at = r#"
use std::string::String;
fn main() {
    let s = String::from_str("hi");
    let _b = s.byte_at(10);
}
"#;
    let (ok, _, stderr) = check_source_cli("bad_str_at", bad_str_at);
    assert!(!ok, "expected unproved String::byte_at(10) to fail");
    assert!(stderr.contains("requires"), "stderr: {stderr}");

    assemble_all_four_targets("heap_containers", source);
}

#[test]
fn scope_aware_borrow_and_lifetime_checker() {
    // Rejections
    let reject_cases = [
        (
            "ret_local_ref",
            "fn bad() -> &i64 { let x: i64 = 1; &x }",
            "local",
        ),
        (
            "ret_local_mut_ref",
            "fn bad() -> &mut i64 { let mut x: i64 = 1; &mut x }",
            "local",
        ),
        (
            "ret_local_arr_slice",
            "fn bad() -> &[i64] { let a: [i64; 3] = [1, 2, 3]; &a }",
            "local",
        ),
        (
            "ret_local_ref_alias",
            "fn bad() -> &i64 { let x: i64 = 1; let r = &x; return r; }",
            "local",
        ),
        (
            "mutate_while_imm_borrowed",
            "fn bad() { let mut x: i64 = 1; let r = &x; x = 2; println_i64(*r); }",
            "borrowed",
        ),
        (
            "mutate_while_mut_borrowed",
            "fn bad() { let mut x: i64 = 1; let r = &mut x; x = 2; *r = 3; }",
            "borrowed",
        ),
        (
            "mut_borrow_while_imm_borrowed",
            "fn bad() { let mut x: i64 = 1; let r1 = &x; let r2 = &mut x; println_i64(*r1 + *r2); }",
            "borrow",
        ),
        (
            "ret_local_ref_via_call",
            "fn id(p: &i64) -> &i64 { p }\nfn bad() -> &i64 { let x: i64 = 1; id(&x) }",
            "local",
        ),
        (
            "mutate_after_alias_rebind",
            "fn bad() { let mut x: i64 = 1; let mut y: i64 = 2; let mut r = &x; let r2 = r; r = &y; x = 99; println_i64(*r + *r2); }",
            "borrow",
        ),
        (
            "mutate_after_inner_scope_rebind",
            "fn bad() { let mut x: i64 = 1; let mut y: i64 = 2; let mut r = &x; if true { r = &y; } y = 3; println_i64(*r); }",
            "borrow",
        ),
    ];
    for (name, src, needle) in reject_cases {
        let (ok, _, stderr) = check_source_cli(name, src);
        assert!(!ok, "expected {name} to be rejected by borrow checker");
        assert!(
            stderr.to_lowercase().contains(needle),
            "{name} expected '{needle}' in stderr: {stderr}"
        );
    }

    // Valid programs: non-overlapping lexical scopes & returning reborrowed/subslice of input params
    let valid_source = r#"
fn pass_ref(x: &i64) -> &i64 {
    x
}

fn tail_slice(s: &[i64]) -> &[i64]
    requires { len(s) > 0 }
    ensures { len(result) == len(s) - 1 }
{
    &s[1..len(s)]
}

fn main() {
    let mut x: i64 = 10;
    {
        let r = &x;
        println_i64(*r);
    }
    x = 20;
    {
        let rm = &mut x;
        *rm += 5;
    }
    println_i64(x);

    let y: i64 = 99;
    let ry = pass_ref(&y);
    println_i64(*ry);

    let arr: [i64; 4] = [10, 20, 30, 40];
    let sub = tail_slice(&arr);
    assert { len(sub) == 3 };
    println_i64(sub[0] + sub[2]);
}
"#;
    let (code, stdout, stderr) = run_source_native("valid_borrows", valid_source, false, true);
    assert_eq!(code, 0, "stderr: {stderr}");
    assert_eq!(stdout, "10\n25\n99\n60\n");
}

#[test]
fn extern_c_ffi_abi_unsafe_gate_and_cert_audit() {
    let source = r#"
extern "C" {
    fn abs(x: i32) -> i32;
    fn strlen(p: HeapPtr<u8>) -> usize;
    fn sqrt(x: f64) -> f64
        requires { x >= 0.0 }
        ensures { result >= 0.0 };
    fn fabs(x: f64) -> f64;
    fn ldexp(x: f64, exp: i32) -> f64;
    fn fmod(x: f64, y: f64) -> f64;
}

fn main() {
    let a: i32 = unsafe { abs(-42) };
    let msg = "rattle-ffi";
    let n: usize = unsafe { strlen(str_ptr(msg)) };
    let r: f64 = unsafe { sqrt(16.0) };
    let fa: f64 = unsafe { fabs(-3.5) };
    let ld: f64 = unsafe { ldexp(1.5, 4) };
    let fm: f64 = unsafe { fmod(10.5, 4.0) };

    assert_approx_f64(r, 4.0, 0.000001);
    assert_approx_f64(fa, 3.5, 0.000001);
    assert_approx_f64(ld, 24.0, 0.000001);
    assert_approx_f64(fm, 2.5, 0.000001);

    println_i64(a as i64);
    println_usize(n);
    println_f64(r);
    println_f64(fa);
    println_f64(ld);
    println_f64(fm);
}
"#;
    for opt in [false, true] {
        let (code, stdout, stderr) = run_source_native("extern_c_ffi", source, false, opt);
        assert_eq!(code, 0, "opt={opt}, stderr: {stderr}");
        assert_eq!(stdout, "42\n10\n4\n3.5\n24\n2.5\n");
    }

    // Calling extern "C" outside unsafe must be rejected
    let unsafe_missing = r#"
extern "C" { fn abs(x: i32) -> i32; }
fn main() { let _v = abs(-5); }
"#;
    let (ok, _, stderr) = check_source_cli("ffi_no_unsafe", unsafe_missing);
    assert!(!ok, "expected extern call outside unsafe to fail");
    assert!(stderr.contains("unsafe"), "stderr: {stderr}");

    // Violating extern "C" concrete f64 precondition must be rejected
    let bad_sqrt = r#"
extern "C" {
    fn sqrt(x: f64) -> f64
        requires { x >= 0.0 }
        ensures { result >= 0.0 };
}
fn main() { let _v = unsafe { sqrt(-1.0) }; }
"#;
    let (ok, _, stderr) = check_source_cli("ffi_bad_sqrt", bad_sqrt);
    assert!(!ok, "expected sqrt(-1.0) to fail precondition");
    assert!(stderr.contains("precondition"), "stderr: {stderr}");

    // Verification report & JSON certificate must audit ffi_calls
    let src_path = unique_tmp("ffi_cert_src", "rt");
    let cert_path = unique_tmp("ffi_cert", "json");
    std::fs::write(&src_path, source).expect("write ffi src");
    let out = Command::new(rattlec_bin())
        .arg("check")
        .arg("--emit-cert")
        .arg(&cert_path)
        .arg(&src_path)
        .output()
        .expect("run rattlec check --emit-cert");
    let _ = std::fs::remove_file(&src_path);
    assert!(
        out.status.success(),
        "check failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let rep_stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        rep_stdout.contains("! FFI call (extern \"C\", trusted ABI): abs"),
        "stdout:\n{rep_stdout}"
    );
    assert!(
        rep_stdout.contains("! FFI call (extern \"C\", trusted ABI): sqrt"),
        "stdout:\n{rep_stdout}"
    );
    let cert_json = std::fs::read_to_string(&cert_path).expect("read ffi cert json");
    let _ = std::fs::remove_file(&cert_path);
    assert!(
        cert_json.contains("\"ffi_calls_count\": 6"),
        "cert:\n{cert_json}"
    );
    for sym in ["abs", "strlen", "sqrt", "fabs", "ldexp", "fmod"] {
        assert!(
            cert_json.contains(&format!("\"{sym}\"")),
            "missing '{sym}' in cert:\n{cert_json}"
        );
    }

    assemble_all_four_targets("extern_c_ffi", source);
}

#[test]
fn std_env_io_fs_and_net_real_host_e2e() {
    // 1. std::env: args_count, arg_at, get_var (set / empty / unset)
    let env_src = r#"
use std::option::Option;
use std::string::String;
use std::env::args_count;
use std::env::arg_at;
use std::env::get_var;

fn main() {
    let argc = args_count();
    println_usize(argc);
    let mut i: usize = 1;
    while i < argc {
        let mut a = arg_at(i);
        println_str(a.as_str());
        a.free();
        i += 1;
    }

    match get_var("RATTLE_E2E_VAR") {
        Option::<String>::Some(v) => {
            let mut s = v;
            println_str(s.as_str());
            s.free();
        }
        Option::<String>::None => println_str("MISSING"),
    }
    match get_var("RATTLE_E2E_EMPTY") {
        Option::<String>::Some(v) => {
            let mut s = v;
            print_str("EMPTY:");
            println_usize(s.len());
            s.free();
        }
        Option::<String>::None => println_str("MISSING_EMPTY"),
    }
    match get_var("RATTLE_E2E_UNSET_ZZZ") {
        Option::<String>::Some(v) => {
            let mut s = v;
            println_str(s.as_str());
            s.free();
        }
        Option::<String>::None => println_str("UNSET_OK"),
    }
}
"#;
    let env_exe = build_native_exe("std_env_e2e", env_src, true);
    let env_out = Command::new(&env_exe)
        .args(["alpha", "", "hello world"])
        .env("RATTLE_E2E_VAR", "verified_value")
        .env("RATTLE_E2E_EMPTY", "")
        .env_remove("RATTLE_E2E_UNSET_ZZZ")
        .output()
        .expect("run std_env binary");
    let _ = std::fs::remove_file(&env_exe);
    assert!(
        env_out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&env_out.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&env_out.stdout),
        "4\nalpha\n\nhello world\nverified_value\nEMPTY:0\nUNSET_OK\n"
    );

    // 2. std::io: piped stdin read_line + stderr eprint_str/eprintln_str
    let io_src = r#"
use std::io::eprint_str;
use std::io::eprintln_str;
use std::io::read_line;

fn main() {
    let mut line1 = read_line();
    let mut line2 = read_line();
    println_str(line1.as_str());
    println_str(line2.as_str());
    eprint_str("err:");
    eprintln_str(line1.as_str());
    line1.free();
    line2.free();
}
"#;
    let io_exe = build_native_exe("std_io_e2e", io_src, true);
    let mut io_child = Command::new(&io_exe)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn std_io binary");
    io_child
        .stdin
        .as_mut()
        .unwrap()
        .write_all(b"first line\r\nsecond line")
        .expect("write stdin");
    drop(io_child.stdin.take());
    let io_out = io_child.wait_with_output().expect("wait std_io binary");
    let _ = std::fs::remove_file(&io_exe);
    assert!(io_out.status.success());
    assert_eq!(
        String::from_utf8_lossy(&io_out.stdout),
        "first line\nsecond line\n"
    );
    assert_eq!(String::from_utf8_lossy(&io_out.stderr), "err:first line\n");

    // 3. std::fs: exists, write_string, read_to_string, overwrite empty, remove_file
    let tmp_file = unique_tmp("std_fs_payload", "txt");
    let tmp_file_str = tmp_file.to_string_lossy().to_string();
    let fs_src = format!(
        r#"
use std::option::Option;
use std::string::String;
use std::fs::exists;
use std::fs::read_to_string;
use std::fs::remove_file;
use std::fs::write_string;

fn main() {{
    let p = "{tmp_file_str}";
    assert_eq_bool(exists(p), false);
    assert_eq_bool(remove_file(p), false);
    assert_eq_bool(write_string(p, "hello rattle fs\nline 2"), true);
    assert_eq_bool(exists(p), true);
    match read_to_string(p) {{
        Option::<String>::Some(rb) => {{
            let mut s = rb;
            assert_eq_bool(s.eq_str("hello rattle fs\nline 2"), true);
            println_str(s.as_str());
            s.free();
        }}
        Option::<String>::None => runtime_assert(false),
    }}
    assert_eq_bool(write_string(p, ""), true);
    match read_to_string(p) {{
        Option::<String>::Some(rb) => {{
            let mut s = rb;
            assert_eq_usize(s.len(), 0);
            s.free();
        }}
        Option::<String>::None => runtime_assert(false),
    }}
    assert_eq_bool(remove_file(p), true);
    assert_eq_bool(exists(p), false);
    match read_to_string(p) {{
        Option::<String>::Some(rb) => {{
            let mut s = rb;
            s.free();
            runtime_assert(false);
        }}
        Option::<String>::None => println_str("fs ok"),
    }}
}}
"#
    );
    let (code, stdout, stderr) = run_source_native("std_fs_e2e", &fs_src, false, true);
    let _ = std::fs::remove_file(&tmp_file);
    assert_eq!(code, 0, "stderr: {stderr}");
    assert_eq!(stdout, "hello rattle fs\nline 2\nfs ok\n");

    // 4. std::net server: Rattle binds 127.0.0.1:0, Rust connects and exchanges HTTP request/response
    let server_src = r#"
use std::option::Option;
use std::net::TcpListener;
use std::net::TcpStream;

fn main() {
    match TcpListener::bind("127.0.0.1", 0) {
        Option::<TcpListener>::Some(l) => {
            let mut listener = l;
            println_i64(listener.local_port());
            match listener.accept() {
                Option::<TcpStream>::Some(c) => {
                    let mut conn = c;
                    let mut req = conn.read_string(256);
                    if req.eq_str("GET /ping HTTP/1.1\r\nHost: localhost\r\n\r\n") {
                        let _w = conn.write_str("HTTP/1.1 200 OK\r\nContent-Length: 4\r\n\r\npong");
                    } else {
                        let _w = conn.write_str("BAD_REQ");
                    }
                    req.free();
                    conn.close();
                }
                Option::<TcpStream>::None => runtime_assert(false),
            }
            listener.close();
        }
        Option::<TcpListener>::None => runtime_assert(false),
    }
}
"#;
    let server_exe = build_native_exe("std_net_server_e2e", server_src, true);
    let mut server_child = Command::new(&server_exe)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn rattle tcp server");
    let mut port_line = String::new();
    BufReader::new(server_child.stdout.take().unwrap())
        .read_line(&mut port_line)
        .expect("read bound port");
    let port: u16 = port_line.trim().parse().expect("parse bound port");
    let mut rust_client =
        StdTcpStream::connect(("127.0.0.1", port)).expect("connect to rattle server");
    rust_client
        .write_all(b"GET /ping HTTP/1.1\r\nHost: localhost\r\n\r\n")
        .expect("send HTTP request");
    let mut resp = String::new();
    rust_client
        .read_to_string(&mut resp)
        .expect("read HTTP response");
    assert_eq!(resp, "HTTP/1.1 200 OK\r\nContent-Length: 4\r\n\r\npong");
    let srv_out = server_child.wait_with_output().expect("wait rattle server");
    let _ = std::fs::remove_file(&server_exe);
    assert!(
        srv_out.status.success(),
        "server stderr: {}",
        String::from_utf8_lossy(&srv_out.stderr)
    );

    // 5. std::net client: Rust binds 127.0.0.1:0, Rattle connects and exchanges TCP message
    let rust_listener = StdTcpListener::bind("127.0.0.1:0").expect("bind rust listener");
    let cport = rust_listener.local_addr().unwrap().port();
    let handle = thread::spawn(move || {
        let (mut stream, _) = rust_listener.accept().expect("accept rattle client");
        let mut buf = [0u8; 64];
        let n = stream.read(&mut buf).expect("read client msg");
        assert_eq!(&buf[..n], b"hello from rattle");
        stream.write_all(b"ack from rust").expect("send ack");
    });
    let client_src = format!(
        r#"
use std::option::Option;
use std::net::TcpStream;

fn main() {{
    match TcpStream::connect("127.0.0.1", {cport}) {{
        Option::<TcpStream>::Some(s) => {{
            let mut stream = s;
            assert_eq_i64(stream.write_str("hello from rattle"), 17);
            let mut reply = stream.read_string(64);
            assert_eq_bool(reply.eq_str("ack from rust"), true);
            println_str(reply.as_str());
            reply.free();
            stream.close();
        }}
        Option::<TcpStream>::None => runtime_assert(false),
    }}
}}
"#
    );
    let (code, stdout, stderr) = run_source_native("std_net_client_e2e", &client_src, false, true);
    handle.join().expect("join listener thread");
    assert_eq!(code, 0, "stderr: {stderr}");
    assert_eq!(stdout, "ack from rust\n");

    assemble_all_four_targets("std_net_server", server_src);
    assemble_all_four_targets("std_env_e2e", env_src);
}

#[test]
fn systems_demo_example_runs_formats_and_cross_assembles() {
    let path = manifest_dir().join("examples/systems_demo.rt");
    let source = std::fs::read_to_string(&path).expect("read systems_demo.rt");

    for opt in [false, true] {
        let (code, stdout, stderr) = run_example("examples/systems_demo.rt", opt);
        assert_eq!(code, 0, "opt={opt}, stderr: {stderr}");
        assert_eq!(
            stdout,
            "sqrt(9) = 3\nabs(-42) = 42\nratio = 5.25\n25\n-1\n99\nrattle-v0.3-2026\n420\n2.71828\nrattle-v0.3-2026\npong\n"
        );
    }

    let fmt_out = Command::new(rattlec_bin())
        .arg("fmt")
        .arg("--check")
        .arg(&path)
        .output()
        .expect("run rattlec fmt --check on systems_demo.rt");
    assert!(
        fmt_out.status.success(),
        "fmt --check failed:\nstderr: {}",
        String::from_utf8_lossy(&fmt_out.stderr)
    );

    assemble_all_four_targets("systems_demo", &source);
}

#[test]
fn integer_overflow_soundness_x86_div_and_cert_statuses() {
    // 1. Core regression: `increment(x: i64) ensures { result > x }` must be rejected
    //    without an overflow-preventing precondition, and emit an `unprovable` JSON cert.
    let bad_inc = r#"
fn increment(x: i64) -> i64
    ensures { result > x }
{
    x + 1
}
"#;
    let bad_inc_path = unique_tmp("bad_inc", "rt");
    let unprovable_cert = unique_tmp("bad_inc_cert", "json");
    std::fs::write(&bad_inc_path, bad_inc).expect("write bad_inc");
    let out = Command::new(rattlec_bin())
        .arg("check")
        .arg(&bad_inc_path)
        .arg("--emit-cert")
        .arg(&unprovable_cert)
        .output()
        .expect("check bad_inc");
    assert!(!out.status.success(), "bad increment must be rejected");
    let unprovable_json = std::fs::read_to_string(&unprovable_cert).expect("read unprovable cert");
    assert!(unprovable_json.contains("\"schema_version\": \"1.1\""));
    assert!(unprovable_json.contains("\"verified\": false"));
    assert!(unprovable_json.contains("\"status\": \"unprovable\""));
    assert!(unprovable_json.contains("\"verification_mode\": \"verified\""));
    assert!(unprovable_json.contains("\"arithmetic_semantics\": \"wrapping\""));
    assert!(unprovable_json.contains("\"error\": "));
    let _ = std::fs::remove_file(&bad_inc_path);
    let _ = std::fs::remove_file(&unprovable_cert);

    // 2. With `requires { x < 9223372036854775807 }`, `increment` verifies with status `proved`.
    let good_inc = r#"
fn increment(x: i64) -> i64
    requires { x < 9223372036854775807 }
    ensures { result > x }
{
    x + 1
}
"#;
    let good_inc_path = unique_tmp("good_inc", "rt");
    let proved_cert = unique_tmp("good_inc_cert", "json");
    std::fs::write(&good_inc_path, good_inc).expect("write good_inc");
    let out = Command::new(rattlec_bin())
        .arg("check")
        .arg(&good_inc_path)
        .arg("--emit-cert")
        .arg(&proved_cert)
        .output()
        .expect("check good_inc");
    assert!(
        out.status.success(),
        "good increment failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let proved_json = std::fs::read_to_string(&proved_cert).expect("read proved cert");
    assert!(proved_json.contains("\"schema_version\": \"1.1\""));
    assert!(proved_json.contains("\"verified\": true"));
    assert!(proved_json.contains("\"status\": \"proved\""));
    assert!(proved_json.contains("\"arithmetic_semantics\": \"wrapping\""));
    let _ = std::fs::remove_file(&proved_cert);

    // `--unproved --emit-cert` reports `runtime_checked`.
    let unproved_cert = unique_tmp("unproved_inc_cert", "json");
    let out = Command::new(rattlec_bin())
        .arg("check")
        .arg(&good_inc_path)
        .arg("--unproved")
        .arg("--emit-cert")
        .arg(&unproved_cert)
        .output()
        .expect("check good_inc --unproved");
    assert!(out.status.success());
    let unproved_json = std::fs::read_to_string(&unproved_cert).expect("read unproved cert");
    assert!(unproved_json.contains("\"verified\": false"));
    assert!(unproved_json.contains("\"verification_mode\": \"unproved\""));
    assert!(unproved_json.contains("\"status\": \"runtime_checked\""));
    let _ = std::fs::remove_file(&good_inc_path);
    let _ = std::fs::remove_file(&unproved_cert);

    // `unsafe { assume }` reports `proved_with_assumptions`.
    let assumed_src = r#"
fn assumed_ok(x: i64) -> i64
    ensures { result >= 0 }
{
    unsafe {
        assume { x >= 0 };
    }
    x
}
"#;
    let assumed_path = unique_tmp("assumed_ok", "rt");
    let assumed_cert = unique_tmp("assumed_cert", "json");
    std::fs::write(&assumed_path, assumed_src).expect("write assumed_ok");
    let out = Command::new(rattlec_bin())
        .arg("check")
        .arg(&assumed_path)
        .arg("--emit-cert")
        .arg(&assumed_cert)
        .output()
        .expect("check assumed_ok");
    assert!(
        out.status.success(),
        "assumed_ok failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let assumed_json = std::fs::read_to_string(&assumed_cert).expect("read assumed cert");
    assert!(assumed_json.contains("\"verified\": true"));
    assert!(assumed_json.contains("\"status\": \"proved_with_assumptions\""));
    let _ = std::fs::remove_file(&assumed_path);
    let _ = std::fs::remove_file(&assumed_cert);

    // 3. Adjacent ops & widths must all be rejected when overflow can violate `ensures`/`assert`.
    let unsound_cases = [
        (
            "i64_sub",
            "fn dec(x: i64) -> i64 ensures { result < x } { x - 1 }",
        ),
        (
            "i64_mul",
            "fn dbl(x: i64) -> i64 requires { x > 0 } ensures { result > x } { x * 2 }",
        ),
        (
            "i64_neg",
            "fn neg(x: i64) -> i64 requires { x < 0 } ensures { result > 0 } { -x }",
        ),
        (
            "i64_eq",
            "fn inc(x: i64) -> i64 ensures { result == x + 1 } { x + 1 }",
        ),
        (
            "usize_add",
            "fn uinc(x: usize) -> usize ensures { result > x } { x + 1 }",
        ),
        (
            "usize_sub",
            "fn udec(x: usize) -> usize ensures { result < x } { x - 1 }",
        ),
        (
            "usize_mul",
            "fn udbl(x: usize) -> usize requires { x > 0 } ensures { result > x } { x * 2 }",
        ),
        (
            "usize_to_i64",
            "fn u2i(x: usize) -> i64 ensures { result >= 0 } { x as i64 }",
        ),
        (
            "spec_cast_u8",
            "fn bad_cast(x: i64) -> u8 ensures { result == (x as u8) && result == x } { x as u8 }",
        ),
        (
            "i32_add",
            "fn f(x: i32) { let y: i32 = x + 1; assert { y > x }; }",
        ),
        (
            "u32_add",
            "fn f(x: u32) { let y: u32 = x + 1; assert { y > x }; }",
        ),
        (
            "u8_add",
            "fn f(x: u8) { let y: u8 = x + 1; assert { y > x }; }",
        ),
        (
            "abs_min",
            "use std::math::abs_i64;\nfn f() -> i64 { abs_i64(-9223372036854775808) }",
        ),
        (
            "const_neg_min",
            "const M: i64 = -9223372036854775808;\nconst BAD: i64 = -M;\nfn main() {}",
        ),
        (
            "while_exit_i64",
            "fn f(x: i64) -> i64 ensures { result == 0 } { while x + 1 > x { return 0; } 1 }",
        ),
        (
            "while_exit_i64_inv",
            "fn f(x: i64) -> i64 ensures { result == 0 } { while x + 1 > x invariant { true } { return 0; } 1 }",
        ),
        (
            "while_exit_i64_sub",
            "fn f(x: i64) -> i64 ensures { result == 0 } { while x - 1 < x { return 0; } 1 }",
        ),
        (
            "while_exit_i32",
            "fn f(x: i32) -> i64 ensures { result == 0 } { while x + 1 > x { return 0; } 1 }",
        ),
        (
            "while_exit_u8",
            "fn f(x: u8) -> i64 ensures { result == 0 } { while x + 1 > x { return 0; } 1 }",
        ),
        (
            "while_exit_usize",
            "fn f(x: usize) -> i64 ensures { result == 0 } { while x + 1 > x { return 0; } 1 }",
        ),
        (
            "while_step_dec_wrap",
            "fn f(y: i64) { let mut x: i64 = 0; while x < 9 || y + 1 < y invariant { x >= 0 && x <= 10 } decreases { 8 - x } { x = x + 1; } }",
        ),
    ];
    for (name, src) in unsound_cases {
        let (ok, _, _) = check_source_cli(name, src);
        assert!(!ok, "expected unsound case '{name}' to be rejected");
    }

    // With an overflow-preventing precondition, the `while` exit condition IS proved unreachable.
    let (ok, _, stderr) = check_source_cli(
        "while_exit_i64_guarded",
        "fn f(x: i64) -> i64 requires { x < 9223372036854775807 } ensures { result == 0 } { while x + 1 > x { return 0; } 1 }",
    );
    assert!(ok, "guarded while exit should verify: {stderr}");

    // 4. Sound guarded variants, mixed spec Z comparison, narrow array read bounds,
    //    checked narrow/float/bool consts, and wrapping runtime parity (default & -O).
    let sound_runtime = r#"
use std::math::checked_div_i64;

const U8_SUM: u8 = 200 + 55;
const I32_PROD: i32 = -10 * 3;
const F64_SUM: f64 = 1.5 + 2.5;
const BOOL_AND: bool = true && false;

fn wrap_inc(x: i64) -> i64 { x + 1 }
fn wrap_div(a: i64, b: i64) -> i64
    requires { b != 0 }
{ a / b }
fn wrap_rem(a: i64, b: i64) -> i64
    requires { b != 0 }
{ a % b }

fn safe_usize_inc(x: usize) -> usize
    requires { x < 18446744073709551615 }
    ensures { result > x }
{
    x + 1
}

fn check_mixed_spec(u: usize)
    ensures { u >= -1 }
{}

fn arr_u8_bound(a: &[u8], i: usize) -> u8
    requires { i < len(a) }
    ensures { result <= 255 }
{
    a[i]
}

fn main() {
    let min_i64: i64 = -9223372036854775808;
    println_i64(wrap_inc(9223372036854775807));
    println_i64(wrap_inc(9223372036854775806));
    println_i64(wrap_inc(0));
    println_i64(wrap_inc(-1));
    println_i64(wrap_inc(min_i64));
    println_i64(wrap_div(min_i64, -1));
    println_i64(wrap_rem(min_i64, -1));
    let div_min = checked_div_i64(min_i64, -1);
    println_bool(div_min.is_some());
    assert_eq_i64(U8_SUM as i64, 255);
    assert_eq_i64(I32_PROD as i64, -30);
    assert_approx_f64(F64_SUM, 4.0, 0.000001);
    assert_eq_bool(BOOL_AND, false);
    assert_eq_usize(safe_usize_inc(41), 42);
    check_mixed_spec(18446744073709551615);
    let bytes: [u8; 2] = [10, 250];
    assert_eq_i64(arr_u8_bound(&bytes, 1) as i64, 250);
}
"#;
    for opt in [false, true] {
        let (code, stdout, stderr) = run_source_native("sound_wrapping", sound_runtime, false, opt);
        assert_eq!(code, 0, "opt={opt}, stderr: {stderr}");
        assert_eq!(
            stdout,
            "-9223372036854775808\n9223372036854775807\n1\n0\n-9223372036854775807\n-9223372036854775808\n0\nfalse\n"
        );
    }

    // Per-function report includes div checks eliminated.
    let sound_path = unique_tmp("sound_report", "rt");
    std::fs::write(&sound_path, sound_runtime).expect("write sound_report");
    let rep_out = Command::new(rattlec_bin())
        .arg("check")
        .arg(&sound_path)
        .output()
        .expect("check sound_report");
    let _ = std::fs::remove_file(&sound_path);
    assert!(rep_out.status.success());
    let rep_stdout = String::from_utf8_lossy(&rep_out.stdout);
    assert!(
        rep_stdout.contains("fn wrap_div") && rep_stdout.contains("1 div checks eliminated"),
        "expected per-function div checks eliminated in report:\n{rep_stdout}"
    );

    // x86-64 backends must emit the `i64::MIN / -1` guard (no SIGFPE trap).
    for target in [Target::X86_64_DARWIN, Target::X86_64_LINUX] {
        let art = compile_source(
            sound_runtime,
            &CompileOptions {
                target,
                unproved: false,
                optimize: true,
                base_dir: None,
            },
        )
        .expect("compile x86_64 wrap_div");
        assert!(
            art.assembly.contains("_sdiv_ok_") && art.assembly.contains("_srem_ok_"),
            "expected x86-64 idivq overflow guard in assembly for {target}"
        );
    }
    assemble_all_four_targets("sound_wrapping", sound_runtime);
}

#[test]
fn solver_handles_many_unrelated_bounded_vars_and_implications() {
    let mut extras = String::new();
    for i in 0..55 {
        extras.push_str(&format!("    let _u{i} = opaque_usize(n);\n"));
    }
    let build_src = |guarded: bool| {
        let access = if guarded {
            "if pos < n { let _b = data.byte_at(pos); }"
        } else {
            "let _b = data.byte_at(pos);"
        };
        format!(
            r#"use std::string::String;
use std::vec::Vec;

fn opaque_usize(x: usize) -> usize {{ x }}

fn check_bounded_read(data: &String, mut pos: usize, capture: bool) {{
    let n = data.len();
    let mut buf = String::new();
    let mut out: Vec<u8> = Vec::new();
{extras}    if capture {{
        buf.push_byte(65);
        out.push(65);
    }} else {{
        out.push(66);
    }}
    if pos < n {{
        pos = pos + 1;
    }}
    {access}
    buf.free();
    out.free();
}}

fn main() {{}}
"#
        )
    };

    let (ok, _, stderr) = check_source_cli("solver_components_guarded", &build_src(true));
    assert!(
        ok,
        "expected guarded read with >48 unrelated bounded vars + implications to verify: {stderr}"
    );

    let (ok_bad, _, _) = check_source_cli("solver_components_unguarded", &build_src(false));
    assert!(
        !ok_bad,
        "expected unguarded read with >48 unrelated bounded vars to still be rejected"
    );
}

#[test]
fn spec_pure_calls_and_rejections_d1() {
    let valid_src = r#"
use std::string::String;
use std::vec::Vec;
use std::option::Option;

fn peek(s: &String, n: usize, pos: usize) -> u8
    requires { n <= s.len() && pos < n }
{
    s.byte_at(pos)
}

fn check_owned_and_option(s: String, v: &Vec<i64>, opt: Option<i64>)
    requires { !s.is_empty() && v.len() > 0 && opt.is_some() }
    ensures { s.len() == old(s.len()) && opt.unwrap_or(0) == opt.unwrap_or(1) }
{
    let _b = s.byte_at(0);
    let _x = v.at(0);
    assert { !v.is_empty() };
}

fn main() {}
"#;
    let (ok, _, stderr) = check_source_cli("d1_valid_pure_calls", valid_src);
    assert!(ok, "expected pure spec method calls to verify: {stderr}");

    let rejected_cases = [
        (
            "d1_false_eq_soundness",
            "use std::string::String;\nfn false_eq(a: &String, b: &String) ensures { a.len() == b.len() } {}\nfn main() {}",
        ),
        (
            "d1_mut_method_in_spec",
            "use std::string::String;\nfn bad(s: &mut String) requires { s.clear() } {}\nfn main() {}",
        ),
        (
            "d1_unit_fn_in_spec",
            "fn noop() {}\nfn bad() requires { noop() } {}\nfn main() {}",
        ),
        (
            "d1_requires_callee_in_spec",
            "fn need_pos(x: i64) -> i64 requires { x > 0 } { x }\nfn bad(x: i64) requires { need_pos(x) > 0 } {}\nfn main() {}",
        ),
        (
            "d1_arith_callee_in_spec",
            "fn inc(x: i64) -> i64 { x + 1 }\nfn bad(x: i64) ensures { inc(x) > x } {}\nfn main() {}",
        ),
        (
            "d1_recursive_callee_in_spec",
            "fn rec(x: i64) -> bool { rec(x) }\nfn bad(x: i64) requires { rec(x) } {}\nfn main() {}",
        ),
        (
            "d1_multi_stmt_callee_in_spec",
            "fn multi(x: i64) -> bool { let y = x; y > 0 }\nfn bad(x: i64) requires { multi(x) } {}\nfn main() {}",
        ),
    ];
    for (name, src) in rejected_cases {
        let (ok, _, _) = check_source_cli(name, src);
        assert!(!ok, "expected spec call case '{name}' to be rejected");
    }
}

#[test]
fn merge_sym_val_refs_sound_and_complete_d2() {
    let valid_src = r#"
use std::vec::Vec;

fn bump_ones(a: &Vec<u8>, b: &mut Vec<usize>)
    requires { a.len() == b.len() }
    ensures { b.len() == old(b.len()) }
{
    let n = b.len();
    let mut i: usize = 0;
    while i < n
        invariant { i <= n && a.len() == n && b.len() == n }
    {
        if a.at(i) == 1 {
            let prev = b.at(i);
            b.set(i, prev + 1);
            assert { b.len() == n };
        }
        i += 1;
    }
}

fn both_zero(p: &mut i64, flag: bool)
    ensures { *p == 0 }
{
    if flag {
        *p = 0;
    } else {
        *p = 0;
    }
}

fn main() {}
"#;
    let (ok, _, stderr) = check_source_cli("d2_valid_ref_merge", valid_src);
    assert!(ok, "expected ref merging cases to verify: {stderr}");

    let rejected_cases = [
        (
            "d2_false_mut_if",
            "fn false_mut_if(p: &mut i64, flag: bool) ensures { *p == 0 } { if flag { *p = 0; } }\nfn main() {}",
        ),
        (
            "d2_false_mut_match",
            "fn false_mut_match(p: &mut i64, k: i64) ensures { *p == 0 } { match k { 0 => { *p = 0; }, _ => {} }; }\nfn main() {}",
        ),
        (
            "d2_mismatched_ref_rebind",
            "fn bad(flag: bool) -> i64 ensures { result == 2 } { let a: i64 = 1; let b: i64 = 2; let mut r = &a; if flag { r = &b; } return *r; }\nfn main() {}",
        ),
    ];
    for (name, src) in rejected_cases {
        let (ok, _, stderr) = check_source_cli(name, src);
        assert!(
            !ok && stderr.contains("error[verify]"),
            "expected ref merge case '{name}' to fail verification, got ok={ok}, stderr={stderr}"
        );
    }
}

#[test]
fn while_break_exit_tag_preserves_facts_and_rejects_broken_inv_d3() {
    let valid_src = r#"
use std::vec::Vec;

struct S {
    a: Vec<usize>,
    b: Vec<usize>,
}

fn noop(x: &mut Vec<usize>)
    ensures { x.len() == old(x.len()) }
{}

fn test_break(s: &mut S, n: usize, flag: bool)
    requires { s.a.len() == n && s.b.len() == n }
    ensures { s.a.len() == s.b.len() }
{
    let mut i: usize = 0;
    while i < n
        invariant { s.a.len() == n && s.b.len() == n }
    {
        noop(&mut s.a);
        if flag {
            break;
        }
        i += 1;
    }
}

fn while_true_break() -> i64
    ensures { result == 7 }
{
    let mut x: i64 = 0;
    while true {
        x = 7;
        break;
    }
    x
}

fn multi_break(flag1: bool, flag2: bool) -> i64
    ensures { result >= 1 && result <= 3 }
{
    let mut x: i64 = 3;
    while x > 2 invariant { x >= 2 && x <= 3 } {
        if flag1 {
            x = 1;
            break;
        }
        if flag2 {
            x = 2;
            break;
        }
        x = 2;
    }
    x
}

fn main() {}
"#;
    let (ok, _, stderr) = check_source_cli("d3_valid_breaks", valid_src);
    assert!(ok, "expected valid break merge cases to verify: {stderr}");

    let (ok_bad, _, stderr_bad) = check_source_cli(
        "d3_false_break_inv",
        r#"
fn false_break_inv(x: &mut i64, flag: bool)
    requires { *x == 0 }
    ensures { *x == 0 }
{
    let mut i: usize = 0;
    while i < 1 invariant { *x == 0 } {
        *x = 1;
        if flag {
            break;
        }
        let _z = 0;
        *x = 0;
        i += 1;
    }
}
fn main() {}
"#,
    );
    assert!(
        !ok_bad && stderr_bad.contains("error[verify]"),
        "expected broken invariant on break to fail verification, got ok={ok_bad}, stderr={stderr_bad}"
    );
}

#[test]
fn cross_module_diagnostics_report_defining_file_and_cert_d4() {
    let dir = unique_tmp("d4_cross_mod", "dir");
    std::fs::create_dir_all(&dir).expect("mkdir");

    // 1. Verifier error in helper.rt + --emit-cert JSON error field
    let helper = "pub fn bad(x: i64) -> i64\n    ensures { result > 0 }\n{\n    x\n}\n";
    let main_verify = "mod helper;\nuse helper::bad;\nfn main() {\n    let _y = bad(1);\n}\n";
    std::fs::write(dir.join("helper.rt"), helper).expect("write helper");
    std::fs::write(dir.join("main.rt"), main_verify).expect("write main");
    let cert_path = dir.join("cert.json");
    let out = Command::new(rattlec_bin())
        .args(["check"])
        .arg(dir.join("main.rt"))
        .arg("--emit-cert")
        .arg(&cert_path)
        .output()
        .expect("run rattlec check");
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("helper.rt:2:") && stderr.contains("ensures { result > 0 }"),
        "expected helper.rt:2 snippet in verifier diagnostic:\n{stderr}"
    );
    let cert = std::fs::read_to_string(&cert_path).expect("read cert");
    assert!(
        cert.contains("helper.rt:2:") && cert.contains("\"status\": \"unprovable\""),
        "expected helper.rt:2 in unprovable cert error:\n{cert}"
    );

    // 2. Parse error in imported module
    std::fs::write(dir.join("bad_parse.rt"), "pub fn broken( {\n").expect("write bad_parse");
    std::fs::write(dir.join("main_parse.rt"), "mod bad_parse;\nfn main() {}\n")
        .expect("write main_parse");
    let out_parse = Command::new(rattlec_bin())
        .arg("check")
        .arg(dir.join("main_parse.rt"))
        .output()
        .expect("run parse check");
    assert!(!out_parse.status.success());
    let stderr_parse = String::from_utf8_lossy(&out_parse.stderr);
    assert!(
        stderr_parse.contains("bad_parse.rt:1:") && stderr_parse.contains("pub fn broken("),
        "expected bad_parse.rt:1 snippet:\n{stderr_parse}"
    );

    // 3. Typecheck error in imported module
    std::fs::write(
        dir.join("bad_ty.rt"),
        "pub fn wrong() -> i64 {\n    true\n}\n",
    )
    .expect("write bad_ty");
    std::fs::write(dir.join("main_ty.rt"), "mod bad_ty;\nfn main() {}\n").expect("write main_ty");
    let out_ty = Command::new(rattlec_bin())
        .arg("check")
        .arg(dir.join("main_ty.rt"))
        .output()
        .expect("run typeck check");
    assert!(!out_ty.status.success());
    let stderr_ty = String::from_utf8_lossy(&out_ty.stderr);
    assert!(
        stderr_ty.contains("bad_ty.rt:1:") && stderr_ty.contains("pub fn wrong() -> i64 {"),
        "expected bad_ty.rt:1 snippet:\n{stderr_ty}"
    );

    // 4. Unit-level check that <std::...> diagnostics resolve to stdlib source
    let mut map = rattle_arm::span::SourceMap::new();
    let _entry = map.add("main.rt", "fn main() {}\n");
    let std_id = map.add(
        "<std::math>",
        "pub fn abs_i64(x: i64) -> i64\n{\n    x\n}\n",
    );
    let diag = rattle_arm::span::Diagnostic::new(
        rattle_arm::span::DiagStage::Verifier,
        Some(rattle_arm::span::Span::new(35, 36).with_file(std_id)),
        "synthetic std error",
    )
    .resolve_in(&map);
    let rendered = diag.render("main.rt", "fn main() {}\n");
    assert!(
        rendered.contains("<std::math>:3:") && rendered.contains("    x"),
        "expected <std::math>:3 snippet:\n{rendered}"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn std_process_exit_codes_and_diverging_contract_d5() {
    let src = r#"
use std::env::args_count;
use std::process::exit;

fn div_or_exit(a: i64, b: i64) -> i64 {
    if b == 0 {
        exit(7);
    }
    a / b
}

fn main() {
    if args_count() > 1 {
        exit(42);
    }
    println_i64(div_or_exit(20, 4));
}
"#;
    for opt in [false, true] {
        let (code, stdout, stderr) = run_source_native("d5_exit_ok", src, false, opt);
        assert_eq!(code, 0, "opt={opt}, stderr: {stderr}");
        assert_eq!(stdout, "5\n");

        let path = unique_tmp("d5_exit_42", "rt");
        let bin = unique_tmp("d5_exit_42_bin", "out");
        std::fs::write(&path, src).expect("write d5_exit_42");
        let mut cmd = Command::new(rattlec_bin());
        cmd.args(["build"]).arg(&path).arg("-o").arg(&bin);
        if opt {
            cmd.arg("-O");
        }
        let build = cmd.output().expect("build d5_exit_42");
        assert!(
            build.status.success(),
            "build failed (opt={opt}): {}",
            String::from_utf8_lossy(&build.stderr)
        );
        let run = Command::new(&bin).arg("trigger").output().expect("run d5");
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(&bin);
        assert_eq!(run.status.code(), Some(42), "opt={opt}");
    }

    // Confirm `div_or_exit` eliminated its div-by-zero check via `exit`'s `ensures { false }`.
    let path = unique_tmp("d5_div_elim", "rt");
    std::fs::write(&path, src).expect("write d5_div_elim");
    let chk = Command::new(rattlec_bin())
        .arg("check")
        .arg(&path)
        .output()
        .expect("check d5");
    let _ = std::fs::remove_file(&path);
    assert!(chk.status.success());
    let stdout = String::from_utf8_lossy(&chk.stdout);
    assert!(
        stdout.contains("fn div_or_exit") && stdout.contains("1 div checks eliminated"),
        "expected div check eliminated after exit(7):\n{stdout}"
    );
}

#[test]
fn block_ended_control_flow_terminates_stmt_before_deref_d9() {
    let src = r#"
fn break_then_deref(x: &mut i64, flag: bool)
    requires { *x == 0 }
{
    let mut i: usize = 0;
    while i < 1 {
        *x = 1;
        if flag {
            break;
        }
        *x = 0;
        i += 1;
    }
}

fn if_then_tail_deref(flag: bool) -> i64 {
    let a: i64 = 1;
    let b: i64 = 2;
    let mut r = &a;
    if flag {
        r = &b;
    }
    *r
}

fn if_then_tail_deref_same_line(flag: bool) -> i64 {
    let a: i64 = 1;
    let b: i64 = 2;
    let mut r = &a;
    if flag { r = &b; } *r
}

fn while_then_deref(x: &mut i64) {
    let mut i: usize = 0;
    while i < 2 { i += 1; } *x = 5;
}

fn match_then_deref(x: &mut i64, k: i64) {
    match k {
        0 => { *x = 1; },
        _ => { *x = 2; },
    } *x = 9;
}

fn expr_positions_still_work(c: bool) -> i64
    ensures { c ==> result == 6 }
    ensures { !c ==> result == 9 }
{
    let v = if c { 1 } else { 2 } + 3;
    let w = (if c { 2 } else { 3 }) * 3;
    if c { let _ = v; } (if c { 2 } else { 3 }) * 3 + (w - w)
}

fn main() {
    let mut x: i64 = 0;
    break_then_deref(&mut x, false);
    assert_eq_i64(x, 0);
    assert_eq_i64(if_then_tail_deref(true), 2);
    assert_eq_i64(if_then_tail_deref(false), 1);
    assert_eq_i64(if_then_tail_deref_same_line(true), 2);
    while_then_deref(&mut x);
    assert_eq_i64(x, 5);
    match_then_deref(&mut x, 0);
    assert_eq_i64(x, 9);
    assert_eq_i64(expr_positions_still_work(true), 6);
    assert_eq_i64(expr_positions_still_work(false), 9);
}
"#;
    for opt in [false, true] {
        let (code, _, stderr) = run_source_native("d9_stmt_boundary", src, false, opt);
        assert_eq!(code, 0, "opt={opt}, stderr: {stderr}");
    }
}

#[test]
fn stdlib_fs_binary_append_rename_and_string_helpers() {
    let dir = unique_tmp("r3_fs_bin", "dir");
    std::fs::create_dir_all(&dir).expect("mkdir");
    let p1 = dir.join("wal.bin").to_string_lossy().to_string();
    let p2 = dir.join("wal.new").to_string_lossy().to_string();
    let missing = dir.join("missing.bin").to_string_lossy().to_string();

    let src = format!(
        r#"
use std::fs::{{append_bytes, append_string, exists, read_bytes, remove_file, rename, write_bytes, write_string}};
use std::option::Option;
use std::string::{{String, str_byte_at}};
use std::vec::Vec;

fn main() {{
    let p1 = "{p1}";
    let p2 = "{p2}";
    let missing = "{missing}";

    let miss = read_bytes(missing);
    assert_eq_bool(miss.is_none(), true);

    // str_byte_at + memcpy-backed push_str
    assert_eq_i64(str_byte_at("Rattle", 0) as i64, 82);
    assert_eq_i64(str_byte_at("Rattle", 5) as i64, 101);
    let mut s = String::from_str("ab");
    s.push_str("cdef");
    s.push_str("");
    assert_eq_bool(s.eq_str("abcdef"), true);
    s.free();

    // Empty write_bytes creates 0-byte file; read_bytes returns Some(empty Vec)
    let mut empty: Vec<u8> = Vec::new();
    assert_eq_bool(write_bytes(p1, &empty), true);
    assert_eq_bool(append_bytes(p1, &empty), true);
    assert_eq_bool(exists(p1), true);
    match read_bytes(p1) {{
        Option::<Vec<u8>>::Some(b) => {{
            let mut bv = b;
            assert_eq_usize(bv.len(), 0);
            bv.free();
        }},
        Option::<Vec<u8>>::None => assert_eq_bool(true, false),
    }}
    empty.free();

    // Binary write/append preserving embedded NUL and 0xFF
    let mut data: Vec<u8> = Vec::new();
    data.push(0);
    data.push(65);
    data.push(255);
    assert_eq_bool(write_bytes(p1, &data), true);
    let mut tail: Vec<u8> = Vec::new();
    tail.push(1);
    tail.push(0);
    tail.push(66);
    assert_eq_bool(append_bytes(p1, &tail), true);
    assert_eq_bool(append_string(p1, "Z"), true);
    data.free();
    tail.free();

    // Atomic rename and verify full contents
    assert_eq_bool(rename(p1, p2), true);
    assert_eq_bool(exists(p1), false);
    assert_eq_bool(exists(p2), true);
    match read_bytes(p2) {{
        Option::<Vec<u8>>::Some(got) => {{
            let mut gv = got;
            assert_eq_usize(gv.len(), 7);
            if gv.len() == 7 {{
                assert_eq_i64(gv.at(0) as i64, 0);
                assert_eq_i64(gv.at(1) as i64, 65);
                assert_eq_i64(gv.at(2) as i64, 255);
                assert_eq_i64(gv.at(3) as i64, 1);
                assert_eq_i64(gv.at(4) as i64, 0);
                assert_eq_i64(gv.at(5) as i64, 66);
                assert_eq_i64(gv.at(6) as i64, 90);
            }}
            gv.free();
        }},
        Option::<Vec<u8>>::None => assert_eq_bool(true, false),
    }}
    assert_eq_bool(remove_file(p2), true);
    assert_eq_bool(write_string("/dev/null", "x"), true);
}}
"#
    );

    for opt in [false, true] {
        let (code, _, stderr) = run_source_native("r3_fs_bin", &src, false, opt);
        assert_eq!(code, 0, "opt={opt}, stderr: {stderr}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn cli_subcommand_help_d8() {
    for sub in [
        "new", "check", "build", "run", "test", "fmt", "lsp", "emit-mir", "emit-asm", "targets",
    ] {
        for flag in ["--help", "-h"] {
            let out = Command::new(rattlec_bin())
                .args([sub, flag])
                .output()
                .expect("run subcommand help");
            assert!(
                out.status.success(),
                "expected 'rattlec {sub} {flag}' exit 0, got {:?}, stderr: {}",
                out.status.code(),
                String::from_utf8_lossy(&out.stderr)
            );
            let stdout = String::from_utf8_lossy(&out.stdout);
            assert!(
                stdout.contains(&format!("rattlec {sub}")),
                "expected help for '{sub}', got:\n{stdout}"
            );
        }
    }
}

#[test]
fn build_obj_no_main_links_with_c_driver_d7() {
    let dir = unique_tmp("d7_no_main", "dir");
    std::fs::create_dir_all(&dir).expect("mkdir");
    let rt_path = dir.join("libmath.rt");
    let obj_path = dir.join("libmath.o");
    let c_path = dir.join("driver.c");
    let exe_path = dir.join("driver");

    let rt_src = r#"
pub fn add_checked(a: i64, b: i64) -> i64
    requires { a >= -1000 && a <= 1000 && b >= -1000 && b <= 1000 }
    ensures { result == a + b }
{
    a + b
}

fn main() {
    println_i64(add_checked(1, 2));
}
"#;
    std::fs::write(&rt_path, rt_src).expect("write rt");

    // 1. emit-asm --no-main must omit C main and __rt_init_args.
    let asm_out = Command::new(rattlec_bin())
        .args(["emit-asm", "--no-main"])
        .arg(&rt_path)
        .output()
        .expect("emit-asm --no-main");
    assert!(
        asm_out.status.success(),
        "emit-asm failed: {}",
        String::from_utf8_lossy(&asm_out.stderr)
    );
    let asm = String::from_utf8_lossy(&asm_out.stdout);
    assert!(
        !asm.contains(".globl _main")
            && !asm.contains(".globl main")
            && !asm.contains("__rt_init_args"),
        "expected --no-main assembly to omit main/__rt_init_args:\n{asm}"
    );
    assert!(
        asm.contains("rt_fn_add_checked"),
        "expected exported rt_fn_add_checked symbol:\n{asm}"
    );

    // 2. --no-main without --obj on build must fail clearly.
    let bad_build = Command::new(rattlec_bin())
        .args(["build", "--no-main"])
        .arg(&rt_path)
        .output()
        .expect("build --no-main without --obj");
    assert!(!bad_build.status.success());

    // 3. build --obj --no-main links cleanly into an external C main() driver.
    let build_obj = Command::new(rattlec_bin())
        .args(["build", "--obj", "--no-main", "-O"])
        .arg(&rt_path)
        .arg("-o")
        .arg(&obj_path)
        .output()
        .expect("build --obj --no-main");
    assert!(
        build_obj.status.success(),
        "build --obj --no-main failed: {}",
        String::from_utf8_lossy(&build_obj.stderr)
    );

    let c_src = r#"
#include <stdint.h>
#include <stdio.h>
extern int64_t rt_fn_add_checked(int64_t a, int64_t b);
int main(void) {
    int64_t r = rt_fn_add_checked(19, 23);
    printf("%lld\n", (long long)r);
    return (r == 42) ? 0 : 1;
}
"#;
    std::fs::write(&c_path, c_src).expect("write driver.c");
    let link = Command::new("cc")
        .arg(&c_path)
        .arg(&obj_path)
        .arg("-o")
        .arg(&exe_path)
        .output()
        .expect("link C driver");
    assert!(
        link.status.success(),
        "cc link failed: {}",
        String::from_utf8_lossy(&link.stderr)
    );
    let run = Command::new(&exe_path).output().expect("run driver");
    assert!(run.status.success(), "driver exit {:?}", run.status.code());
    assert_eq!(String::from_utf8_lossy(&run.stdout), "42\n");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn result_field_method_in_ensures_and_field_visibility_d10() {
    // 1. Calling a pure method on `result.<field>` (and `result.<method>()`) in `ensures`
    let result_src = r#"
use std::vec::Vec;
use std::string::String;

struct S {
    v: Vec<usize>,
    s: String,
}

impl S {
    pub fn new() -> S
        ensures { result.v.len() == 0 && result.s.is_empty() }
    {
        S { v: Vec::<usize>::new(), s: String::new() }
    }
}

fn empty_vec() -> Vec<i64>
    ensures { result.len() == 0 }
{
    Vec::<i64>::new()
}

fn main() {
    let mut s = S::new();
    let mut v = empty_vec();
    s.v.free();
    s.s.free();
    v.free();
}
"#;
    let (ok, _, stderr) = check_source_cli("d10_result_field_method", result_src);
    assert!(
        ok,
        "expected result.field.method() in ensures to verify: {stderr}"
    );

    // 2. Cross-module private field read, write, struct literal, and spec access must fail
    let dir = unique_tmp("d10_field_vis", "dir");
    std::fs::create_dir_all(&dir).expect("mkdir");
    std::fs::write(
        dir.join("secret.rt"),
        "pub struct Boxed {\n    secret: i64,\n    pub open: i64,\n}\nimpl Boxed {\n    pub fn new(x: i64) -> Boxed { Boxed { secret: x, open: x } }\n    pub fn get(&self) -> i64 { self.secret }\n}\n",
    )
    .expect("write secret.rt");

    for (name, main_src) in [
        (
            "read_priv.rt",
            "mod secret;\nuse secret::Boxed;\nfn main() { let b = Boxed::new(1); let _x = b.secret; }\n",
        ),
        (
            "write_priv.rt",
            "mod secret;\nuse secret::Boxed;\nfn main() { let mut b = Boxed::new(1); b.secret = 2; }\n",
        ),
        (
            "lit_priv.rt",
            "mod secret;\nuse secret::Boxed;\nfn main() { let _b = Boxed { secret: 1, open: 2 }; }\n",
        ),
        (
            "spec_priv_std.rt",
            "use std::string::String;\nfn f(s: &String) requires { s.len > 0 } {}\nfn main() {}\n",
        ),
    ] {
        let p = dir.join(name);
        std::fs::write(&p, main_src).expect("write main");
        let out = Command::new(rattlec_bin())
            .arg("check")
            .arg(&p)
            .output()
            .expect("check vis");
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(
            !out.status.success() && err.contains("is private"),
            "expected '{name}' to fail with private field error, got ok={}, stderr={err}",
            out.status.success()
        );
    }

    // 3. Cross-module `pub` field read/write and `get()` method succeed
    let ok_path = dir.join("ok_pub.rt");
    std::fs::write(
        &ok_path,
        "mod secret;\nuse secret::Boxed;\nfn main() { let mut b = Boxed::new(3); b.open = 4; println_i64(b.open + b.get()); }\n",
    )
    .expect("write ok_pub");
    let ok_out = Command::new(rattlec_bin())
        .arg("check")
        .arg(&ok_path)
        .output()
        .expect("check ok_pub");
    assert!(
        ok_out.status.success(),
        "expected pub field access to succeed: {}",
        String::from_utf8_lossy(&ok_out.stderr)
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn short_circuit_rhs_state_flow_and_soundness_d13() {
    let valid_src = r#"
use std::vec::Vec;

fn pick_second(v: &Vec<usize>, a: usize, b: usize) -> usize {
    if a < v.len() && b < v.len() {
        v.at(b)
    } else {
        0
    }
}

fn pick_second_or(v: &Vec<usize>, a: usize, b: usize) -> usize {
    if a >= v.len() || b >= v.len() {
        0
    } else {
        v.at(b)
    }
}

fn dead_rhs_safe() -> bool {
    let a = false && (1 / 0 == 0);
    let b = true || (1 / 0 == 0);
    !a && b
}

fn rhs_return(flag: bool) -> i64
    ensures { (flag ==> result == 1) && (!flag ==> result == 2) }
{
    if flag && ({ return 1; true }) {
        return 3;
    }
    2
}

fn always_eval_rhs(p: &mut i64) -> i64
    ensures { *p == 5 && result == 5 }
{
    if true && ({ *p = 5; true }) {
        return *p;
    }
    0
}

fn main() {}
"#;
    let (ok, _, stderr) = check_source_cli("d13_valid_short_circuit", valid_src);
    assert!(ok, "expected valid short-circuit cases to verify: {stderr}");

    for (name, src) in [
        (
            "d13_and_mut_soundness",
            "fn set_one(p: &mut i64) -> bool ensures { *p == 1 } { *p = 1; true }\nfn bad(p: &mut i64, flag: bool) requires { *p == 0 } ensures { *p == 0 } { if flag && set_one(p) {} }\nfn main() {}",
        ),
        (
            "d13_or_mut_soundness",
            "fn set_one(p: &mut i64) -> bool ensures { *p == 1 } { *p = 1; true }\nfn bad(p: &mut i64, flag: bool) requires { *p == 0 } ensures { *p == 0 } { if flag || set_one(p) {} }\nfn main() {}",
        ),
        (
            "d13_and_rhs_false_post",
            "fn rhs_return(flag: bool) -> i64 ensures { result == 2 } { if flag && ({ return 1; true }) { return 3; } 2 }\nfn main() {}",
        ),
    ] {
        let (ok_bad, _, stderr_bad) = check_source_cli(name, src);
        assert!(
            !ok_bad && stderr_bad.contains("error[verify]"),
            "expected '{name}' to fail verification, got ok={ok_bad}, stderr={stderr_bad}"
        );
    }
}

#[test]
fn std_net_timeouts_binary_eof_and_disconnect() {
    let src = r#"
use std::net::{TcpListener, TcpStream};
use std::option::Option;
use std::vec::Vec;

fn main() {
    let lopt = TcpListener::bind("127.0.0.1", 0);
    match lopt {
        Option::<TcpListener>::Some(l) => {
            let mut listener = l;
            let port = listener.local_port();
            assert_eq_bool(port > 0, true);
            assert_eq_bool(listener.set_accept_timeout_ms(-1), false);
            assert_eq_bool(listener.set_accept_timeout_ms(50), true);

            // Accept timeout with no pending client returns None.
            let no_client = listener.accept();
            assert_eq_bool(no_client.is_none(), true);

            // Connect and accept over loopback.
            let copt = TcpStream::connect("127.0.0.1", port);
            match copt {
                Option::<TcpStream>::Some(c) => {
                    let mut client = c;
                    let sopt = listener.accept();
                    match sopt {
                        Option::<TcpStream>::Some(s) => {
                            let mut server = s;
                            assert_eq_bool(server.set_read_timeout_ms(-1), false);
                            assert_eq_bool(server.set_read_timeout_ms(50), true);
                            assert_eq_bool(server.set_write_timeout_ms(50), true);

                            // Idle read times out -> None (distinct from EOF).
                            let timed_out = server.read_bytes(16);
                            assert_eq_bool(timed_out.is_none(), true);

                            // Binary write/read with embedded NUL and 0xFF.
                            let mut empty: Vec<u8> = Vec::new();
                            assert_eq_i64(client.write_bytes(&empty), 0);
                            empty.free();

                            let mut payload: Vec<u8> = Vec::new();
                            payload.push(0);
                            payload.push(72);
                            payload.push(255);
                            assert_eq_i64(client.write_bytes(&payload), 3);
                            payload.free();

                            let zero_rd = server.read_bytes(0);
                            match zero_rd {
                                Option::<Vec<u8>>::Some(b) => {
                                    let mut bv = b;
                                    assert_eq_usize(bv.len(), 0);
                                    bv.free();
                                },
                                Option::<Vec<u8>>::None => assert_eq_bool(true, false),
                            }

                            let got_opt = server.read_bytes(16);
                            match got_opt {
                                Option::<Vec<u8>>::Some(b) => {
                                    let mut bv = b;
                                    assert_eq_usize(bv.len(), 3);
                                    if bv.len() == 3 {
                                        assert_eq_i64(bv.at(0) as i64, 0);
                                        assert_eq_i64(bv.at(1) as i64, 72);
                                        assert_eq_i64(bv.at(2) as i64, 255);
                                    }
                                    bv.free();
                                },
                                Option::<Vec<u8>>::None => assert_eq_bool(true, false),
                            }

                            // Clean EOF after peer close -> Some(empty Vec).
                            client.close();
                            let eof_opt = server.read_bytes(16);
                            match eof_opt {
                                Option::<Vec<u8>>::Some(b) => {
                                    let mut bv = b;
                                    assert_eq_usize(bv.len(), 0);
                                    bv.free();
                                },
                                Option::<Vec<u8>>::None => assert_eq_bool(true, false),
                            }

                            // Writing repeatedly after peer close returns -1 without SIGPIPE crash.
                            let mut junk: Vec<u8> = Vec::new();
                            let mut k: usize = 0;
                            while k < 4096 {
                                junk.push(65);
                                k += 1;
                            }
                            let mut saw_err = false;
                            let mut tries: usize = 0;
                            while tries < 256 {
                                let rc = server.write_bytes(&junk);
                                if rc < 0 {
                                    saw_err = true;
                                    break;
                                }
                                tries += 1;
                            }
                            junk.free();
                            assert_eq_bool(saw_err, true);
                            server.close();
                        },
                        Option::<TcpStream>::None => assert_eq_bool(true, false),
                    }
                    client.close();
                },
                Option::<TcpStream>::None => assert_eq_bool(true, false),
            }
            listener.close();
        },
        Option::<TcpListener>::None => assert_eq_bool(true, false),
    }
}
"#;
    for opt in [false, true] {
        let (code, _, stderr) = run_source_native("r4_net_timeouts", src, false, opt);
        assert_eq!(code, 0, "opt={opt}, stderr: {stderr}");
    }
}

#[test]
fn cli_broken_pipe_exits_cleanly_d12() {
    use std::io::Read;
    use std::process::Stdio;
    let mut child = Command::new(rattlec_bin())
        .args(["check", "examples/systems_demo.rt"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn rattlec check");
    if let Some(mut stdout) = child.stdout.take() {
        let mut buf = [0u8; 16];
        let _ = stdout.read(&mut buf);
        drop(stdout);
    }
    let out = child.wait_with_output().expect("wait rattlec check");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success() && !stderr.contains("panicked"),
        "expected clean exit on BrokenPipe, got {:?}, stderr:\n{stderr}",
        out.status.code()
    );
}

#[test]
fn formatter_preserves_comments_and_blank_lines_d6() {
    let src = r#"// file header


// constant doc
const LIM: i64 = 10; // inline const

// struct doc
pub struct Pair {
    // field a
    pub a: i64, // trailing a

    pub b: i64,
}

// enum doc
pub enum Kind {
    // variant one
    One, // trailing one
    Two(i64),
}

impl Pair {
    // method doc
    #[total]
    pub fn sum(&self) -> i64
        requires { self.a >= -1000 && self.a <= 1000 && self.b >= -1000 && self.b <= 1000 }
        // between sig and ensures
        ensures { result == self.a + self.b } // trailing ensures
    // between ensures and body
    { // open brace comment
        /* block /* nested */ comment */
        let s = self.a + self.b; // inline stmt

        s
        // before close
    }
}

fn demo(x: i64) -> i64 {
    if x > 0 {
        return x;
    }
    // before else
    else {
        match x {
            // zero arm
            0 => 0, // trailing arm
            _ => -1,
        }
    }
}

fn empty_with_comment() {
    // keep me
}

fn main() {}
// eof comment
"#;
    let f1 = rattle_arm::fmt::format_source(src).expect("format 1");
    let f2 = rattle_arm::fmt::format_source(&f1).expect("format 2");
    assert_eq!(f1, f2, "formatter must be idempotent:\n{f1}");
    for needle in [
        "// file header",
        "// constant doc",
        "// inline const",
        "// struct doc",
        "// field a",
        "// trailing a",
        "// enum doc",
        "// variant one",
        "// trailing one",
        "// method doc",
        "// between sig and ensures",
        "// trailing ensures",
        "// between ensures and body",
        "// open brace comment",
        "/* block /* nested */ comment */",
        "// inline stmt",
        "// before close",
        "// before else",
        "// zero arm",
        "// trailing arm",
        "// keep me",
        "// eof comment",
    ] {
        assert!(f1.contains(needle), "missing comment '{needle}' in:\n{f1}");
    }
    assert!(
        f1.contains("// method doc\n    #[total]\n    pub fn sum"),
        "expected no spurious blank line between comment and #[total]:\n{f1}"
    );
    assert!(
        !f1.contains("\n\n\n"),
        "expected 2+ blank lines collapsed to 1:\n{f1}"
    );
    let (ok, _, stderr) = check_source_cli("d6_formatted", &f1);
    assert!(
        ok,
        "formatted source with comments failed check: {stderr}\n{f1}"
    );
}

#[test]
fn byte_literals_e2e_fmt_and_rejections() {
    let src = r#"const LF: u8 = b'\n';
const QUOTE: u8 = b'"'; // double quote byte comment
const ESC_QUOTE: u8 = b'\"'; // escaped double quote comment
const APOS: u8 = b'\''; // single quote byte comment
const BACKSLASH: u8 = b'\\'; /* block comment after backslash byte */
const DIGIT_SPAN: u8 = b'9' - b'0' + 1;

#[total]
fn classify_byte(b: u8) -> i64
    ensures { b == b'\n' ==> result == 10 }
{
    match b {
        b'\n' => 10,
        b'\r' => 13,
        b'\t' => 9,
        b'\0' => 0,
        b'\\' => 92,
        b'\'' => 39,
        b'"' => 34,
        b'\x41' => 65,
        b'\x7F' => 127,
        b'\x80' => 128,
        b'\xFF' => 255,
        _ => -1,
    }
}

#[total]
fn is_ascii_digit(b: u8) -> bool
    ensures { result == (b >= b'0' && b <= b'9') }
{
    b >= b'0' && b <= b'9'
}

fn main() {
    let a: u8 = b'a';
    let b1 = b'a' + 1;
    let b2 = 1 + b'a';
    assert { a == 97 && 97 == a && b1 == b'b' && b2 == b'b' };
    assert { LF == 10 && QUOTE == 34 && ESC_QUOTE == 34 && APOS == 39 && BACKSLASH == 92 };
    assert { DIGIT_SPAN == 10 };
    assert { is_ascii_digit(b'5') && !is_ascii_digit(b'a') };
    let mut sum: i64 = 0;
    for c in b'0'..b'4' {
        sum += (c - b'0') as i64;
    }
    println_i64(sum);
    println_i64(classify_byte(b'\n'));
    println_i64(classify_byte(b'\r'));
    println_i64(classify_byte(b'\t'));
    println_i64(classify_byte(b'\0'));
    println_i64(classify_byte(b'\\'));
    println_i64(classify_byte(b'\''));
    println_i64(classify_byte(b'"'));
    println_i64(classify_byte(b'A'));
    println_i64(classify_byte(b'\x7f'));
    println_i64(classify_byte(b'\x80'));
    println_i64(classify_byte(b'\xff'));
    println_i64(classify_byte(b'\x01'));
    println_i64(b'\x0A' as i64);
}
"#;

    let f1 = rattle_arm::fmt::format_source(src).expect("format byte literals 1");
    let f2 = rattle_arm::fmt::format_source(&f1).expect("format byte literals 2");
    assert_eq!(f1, f2, "byte literal formatting must be idempotent:\n{f1}");
    for expected in [
        "const QUOTE: u8 = b'\"'; // double quote byte comment",
        "const ESC_QUOTE: u8 = b'\"'; // escaped double quote comment",
        "const APOS: u8 = b'\\''; // single quote byte comment",
        "const BACKSLASH: u8 = b'\\\\'; /* block comment after backslash byte */",
        "b'A' => 65,",
        "b'\\x7f' => 127,",
        "b'\\x80' => 128,",
        "b'\\xff' => 255,",
        "println_i64(b'\\n' as i64);",
    ] {
        assert!(f1.contains(expected), "expected '{expected}' in:\n{f1}");
    }

    for opt in [false, true] {
        let (code, stdout, stderr) = run_source_native("byte_lits", &f1, false, opt);
        assert_eq!(code, 0, "opt={opt}, stderr:\n{stderr}");
        assert_eq!(
            stdout,
            "6\n10\n13\n9\n0\n92\n39\n34\n65\n127\n128\n255\n-1\n10\n"
        );
    }

    let bad_cases = [
        ("empty", "fn main() { let _x = b''; }"),
        ("multi_char", "fn main() { let _x = b'ab'; }"),
        ("non_ascii_e", "fn main() { let _x = b'é'; }"),
        ("non_ascii_cjk", "fn main() { let _x = b'中'; }"),
        ("bad_escape", "fn main() { let _x = b'\\q'; }"),
        ("short_hex", "fn main() { let _x = b'\\x4'; }"),
        ("bad_hex", "fn main() { let _x = b'\\xZZ'; }"),
        ("raw_newline", "fn main() { let _x = b'\n'; }"),
        ("unterminated", "fn main() { let _x = b'a"),
        ("type_mismatch", "fn main() { let _x: i64 = b'a'; }"),
        (
            "neg_pattern",
            "fn f(b: u8) -> i64 { match b { -b'a' => 1, _ => 0 } } fn main() { f(1); }",
        ),
        (
            "pat_type_mismatch",
            "fn f(x: i64) -> i64 { match x { b'a' => 1, _ => 0 } } fn main() { f(1); }",
        ),
    ];
    for (label, bad_src) in bad_cases {
        let (ok, _, _) = check_source_cli(&format!("byte_bad_{label}"), bad_src);
        assert!(!ok, "expected rejection for byte literal case '{label}'");
    }
}

#[test]
fn round6_stdlib_string_math_env_time_e2e() {
    let src = r#"use std::env::{get_var, var};
use std::math::{
    checked_add_i64, checked_add_usize, checked_mul_i64, checked_sub_i64, checked_sub_usize,
    saturating_add_i64, saturating_sub_i64,
};
use std::option::{Option, OptionI64, OptionUsize};
use std::process::exit;
use std::string::{String, parse_i64, parse_usize, str_eq};
use std::time::{monotonic_ms, sleep_ms};

const I64_MIN: i64 = -9223372036854775808;
const I64_MAX: i64 = 9223372036854775807;
const U64_MAX: usize = 18446744073709551615;

fn expect_true(cond: bool, code: i32) {
    if !cond {
        exit(code);
    }
}

fn assert_opt_i64_some(o: OptionI64, want: i64, code: i32) {
    match o {
        OptionI64::Some(v) => expect_true(v == want, code),
        OptionI64::None => exit(code),
    }
}

fn assert_opt_i64_none(o: OptionI64, code: i32) {
    match o {
        OptionI64::Some(_v) => exit(code),
        OptionI64::None => {}
    }
}

fn assert_opt_usize_some(o: OptionUsize, want: usize, code: i32) {
    match o {
        OptionUsize::Some(v) => expect_true(v == want, code),
        OptionUsize::None => exit(code),
    }
}

fn assert_opt_usize_none(o: OptionUsize, code: i32) {
    match o {
        OptionUsize::Some(_v) => exit(code),
        OptionUsize::None => {}
    }
}

fn check_env_label(name: str, expected_mode: i64, expected_val: str, code: i32) {
    let v = var(name);
    let gv = get_var(name);
    match v {
        Option::<String>::None => {
            expect_true(expected_mode == 0 && !gv.is_some(), code);
        }
        Option::<String>::Some(s) => {
            expect_true(expected_mode == 1 && s.eq_str(expected_val), code);
            let mut s_owned = s;
            s_owned.free();
            match gv {
                Option::<String>::Some(gs) => {
                    expect_true(gs.eq_str(expected_val), code);
                    let mut gs_owned = gs;
                    gs_owned.free();
                }
                Option::<String>::None => exit(code),
            }
        }
    }
}

// Verify callers can discharge static proof obligations using std::math contracts.
#[total]
fn prove_math_contracts(a: i64, b: i64, u: usize, v: usize) {
    if b > 0 && a <= I64_MAX - b {
        let r = saturating_add_i64(a, b);
        assert { r == a + b };
    }
    if b > 0 && a > I64_MAX - b {
        let r = saturating_add_i64(a, b);
        assert { r == I64_MAX };
    }
    if v > 0 && u <= U64_MAX - v {
        match checked_add_usize(u, v) {
            OptionUsize::Some(sum) => {
                assert { sum == u + v };
            }
            OptionUsize::None => {
                assert { false };
            }
        }
    }
}

fn main() {
    prove_math_contracts(10, 20, 3, 4);

    // std::string
    expect_true(str_eq("", ""), 1);
    expect_true(str_eq("hello", "hello"), 2);
    expect_true(!str_eq("hello", "world"), 3);
    expect_true(!str_eq("hello", "hell"), 4);

    let mut s = String::from_str("hello, rattle!");
    expect_true(s.eq_str("hello, rattle!"), 5);
    expect_true(s.starts_with("") && s.starts_with("hello") && !s.starts_with("world"), 6);
    expect_true(s.starts_with("hello, rattle!") && !s.starts_with("hello, rattle!x"), 7);
    expect_true(s.ends_with("") && s.ends_with("rattle!") && !s.ends_with("rattle"), 8);
    expect_true(s.ends_with("hello, rattle!") && !s.ends_with("xhello, rattle!"), 9);
    assert_opt_usize_some(s.find_byte(b'h'), 0, 10);
    assert_opt_usize_some(s.find_byte(b','), 5, 11);
    assert_opt_usize_some(s.find_byte(b'!'), 13, 12);
    assert_opt_usize_none(s.find_byte(b'z'), 13);
    s.clear();
    expect_true(s.starts_with("") && s.ends_with("") && !s.starts_with("a") && !s.ends_with("a"), 14);
    assert_opt_usize_none(s.find_byte(b'a'), 15);
    s.push_usize(0);
    expect_true(s.eq_str("0"), 16);
    s.clear();
    s.push_usize(U64_MAX);
    expect_true(s.eq_str("18446744073709551615"), 17);
    s.free();

    assert_opt_i64_some(parse_i64("0"), 0, 20);
    assert_opt_i64_some(parse_i64("-0"), 0, 21);
    assert_opt_i64_some(parse_i64("00"), 0, 22);
    assert_opt_i64_some(parse_i64("+42"), 42, 23);
    assert_opt_i64_some(parse_i64("-42"), -42, 24);
    assert_opt_i64_some(parse_i64("9223372036854775807"), I64_MAX, 25);
    assert_opt_i64_some(parse_i64("-9223372036854775808"), I64_MIN, 26);
    assert_opt_i64_none(parse_i64("9223372036854775808"), 27);
    assert_opt_i64_none(parse_i64("-9223372036854775809"), 28);
    assert_opt_i64_none(parse_i64(""), 29);
    assert_opt_i64_none(parse_i64("+"), 30);
    assert_opt_i64_none(parse_i64("-"), 31);
    assert_opt_i64_none(parse_i64(" 1"), 32);
    assert_opt_i64_none(parse_i64("1 "), 33);
    assert_opt_i64_none(parse_i64("12a"), 34);
    assert_opt_i64_none(parse_i64("++1"), 35);

    assert_opt_usize_some(parse_usize("0"), 0, 40);
    assert_opt_usize_some(parse_usize("00"), 0, 41);
    assert_opt_usize_some(parse_usize("42"), 42, 42);
    assert_opt_usize_some(parse_usize("18446744073709551615"), U64_MAX, 43);
    assert_opt_usize_none(parse_usize("18446744073709551616"), 44);
    assert_opt_usize_none(parse_usize("+1"), 45);
    assert_opt_usize_none(parse_usize("-1"), 46);
    assert_opt_usize_none(parse_usize(""), 47);
    assert_opt_usize_none(parse_usize(" 1"), 48);
    assert_opt_usize_none(parse_usize("1 "), 49);
    assert_opt_usize_none(parse_usize("1a"), 50);

    // std::math
    assert_opt_i64_some(checked_add_i64(0, 0), 0, 60);
    assert_opt_i64_some(checked_add_i64(I64_MAX, 0), I64_MAX, 61);
    assert_opt_i64_some(checked_add_i64(I64_MAX, -1), I64_MAX - 1, 62);
    assert_opt_i64_none(checked_add_i64(I64_MAX, 1), 63);
    assert_opt_i64_some(checked_add_i64(I64_MIN, 0), I64_MIN, 64);
    assert_opt_i64_some(checked_add_i64(I64_MIN, 1), I64_MIN + 1, 65);
    assert_opt_i64_none(checked_add_i64(I64_MIN, -1), 66);
    assert_opt_i64_some(checked_add_i64(I64_MIN, I64_MAX), -1, 67);

    assert_opt_i64_some(checked_sub_i64(0, 0), 0, 70);
    assert_opt_i64_some(checked_sub_i64(I64_MIN, 0), I64_MIN, 71);
    assert_opt_i64_some(checked_sub_i64(I64_MIN, -1), I64_MIN + 1, 72);
    assert_opt_i64_none(checked_sub_i64(I64_MIN, 1), 73);
    assert_opt_i64_some(checked_sub_i64(I64_MAX, 0), I64_MAX, 74);
    assert_opt_i64_none(checked_sub_i64(I64_MAX, -1), 75);
    assert_opt_i64_none(checked_sub_i64(0, I64_MIN), 76);
    assert_opt_i64_some(checked_sub_i64(-1, I64_MAX), I64_MIN, 77);
    assert_opt_i64_none(checked_sub_i64(-2, I64_MAX), 78);

    assert_opt_i64_some(checked_mul_i64(0, I64_MIN), 0, 80);
    assert_opt_i64_some(checked_mul_i64(I64_MIN, 0), 0, 81);
    assert_opt_i64_some(checked_mul_i64(0, I64_MAX), 0, 82);
    assert_opt_i64_some(checked_mul_i64(I64_MAX, 0), 0, 83);
    assert_opt_i64_some(checked_mul_i64(I64_MIN, 1), I64_MIN, 84);
    assert_opt_i64_some(checked_mul_i64(1, I64_MIN), I64_MIN, 85);
    assert_opt_i64_some(checked_mul_i64(I64_MAX, 1), I64_MAX, 86);
    assert_opt_i64_some(checked_mul_i64(1, I64_MAX), I64_MAX, 87);
    assert_opt_i64_some(checked_mul_i64(I64_MAX, -1), -I64_MAX, 88);
    assert_opt_i64_some(checked_mul_i64(-1, I64_MAX), -I64_MAX, 89);
    assert_opt_i64_none(checked_mul_i64(I64_MIN, -1), 90);
    assert_opt_i64_none(checked_mul_i64(-1, I64_MIN), 91);
    assert_opt_i64_none(checked_mul_i64(I64_MIN, I64_MIN), 92);
    assert_opt_i64_none(checked_mul_i64(I64_MAX, I64_MAX), 93);
    assert_opt_i64_none(checked_mul_i64(I64_MAX, 2), 94);
    assert_opt_i64_none(checked_mul_i64(4611686018427387904, 2), 95);
    assert_opt_i64_some(checked_mul_i64(4611686018427387904, -2), I64_MIN, 96);
    assert_opt_i64_some(checked_mul_i64(-6, 7), -42, 97);
    assert_opt_i64_some(checked_mul_i64(-6, -7), 42, 98);

    expect_true(saturating_add_i64(I64_MAX, 1) == I64_MAX, 100);
    expect_true(saturating_add_i64(I64_MAX, I64_MAX) == I64_MAX, 101);
    expect_true(saturating_add_i64(I64_MIN, -1) == I64_MIN, 102);
    expect_true(saturating_add_i64(I64_MIN, I64_MIN) == I64_MIN, 103);
    expect_true(saturating_add_i64(10, -3) == 7, 104);

    expect_true(saturating_sub_i64(I64_MIN, 1) == I64_MIN, 110);
    expect_true(saturating_sub_i64(I64_MIN, I64_MAX) == I64_MIN, 111);
    expect_true(saturating_sub_i64(I64_MAX, -1) == I64_MAX, 112);
    expect_true(saturating_sub_i64(0, I64_MIN) == I64_MAX, 113);
    expect_true(saturating_sub_i64(10, 3) == 7, 114);

    assert_opt_usize_some(checked_add_usize(0, 0), 0, 120);
    assert_opt_usize_some(checked_add_usize(U64_MAX, 0), U64_MAX, 121);
    assert_opt_usize_none(checked_add_usize(U64_MAX, 1), 122);
    assert_opt_usize_none(checked_add_usize(U64_MAX, U64_MAX), 123);
    assert_opt_usize_some(checked_sub_usize(0, 0), 0, 124);
    assert_opt_usize_some(checked_sub_usize(U64_MAX, U64_MAX), 0, 125);
    assert_opt_usize_some(checked_sub_usize(U64_MAX, 1), U64_MAX - 1, 126);
    assert_opt_usize_none(checked_sub_usize(0, 1), 127);
    assert_opt_usize_none(checked_sub_usize(1, U64_MAX), 128);

    // std::env
    check_env_label("RATTLE_R6_UNSET", 0, "", 130);
    check_env_label("RATTLE_R6_EMPTY", 1, "", 131);
    check_env_label("RATTLE_R6_VAL", 1, "hello-r6", 132);

    // std::time
    let t0 = monotonic_ms();
    sleep_ms(-10);
    sleep_ms(0);
    let t1 = monotonic_ms();
    expect_true(t1 >= t0, 140);
    sleep_ms(25);
    let t2 = monotonic_ms();
    expect_true(t2 >= t1 && t2 - t1 >= 15, 141);

    println_i64(42);
}
"#;

    let src_path = unique_tmp("round6_stdlib", "rt");
    std::fs::write(&src_path, src).expect("write round6_stdlib.rt");

    for opt in [false, true] {
        let bin_path = unique_tmp(
            if opt {
                "round6_stdlib_opt"
            } else {
                "round6_stdlib_def"
            },
            "bin",
        );
        let mut build = Command::new(rattlec_bin());
        build.arg("build");
        if opt {
            build.arg("-O");
        }
        build.arg(&src_path).arg("-o").arg(&bin_path);
        let bout = build.output().expect("build round6_stdlib");
        assert!(
            bout.status.success(),
            "build failed (opt={opt}):\nstdout:\n{}\nstderr:\n{}",
            String::from_utf8_lossy(&bout.stdout),
            String::from_utf8_lossy(&bout.stderr)
        );
        let run = Command::new(&bin_path)
            .env_remove("RATTLE_R6_UNSET")
            .env("RATTLE_R6_EMPTY", "")
            .env("RATTLE_R6_VAL", "hello-r6")
            .output()
            .expect("run round6_stdlib");
        let _ = std::fs::remove_file(&bin_path);
        assert_eq!(
            run.status.code(),
            Some(0),
            "runtime failed (opt={opt}), stderr:\n{}",
            String::from_utf8_lossy(&run.stderr)
        );
        assert_eq!(String::from_utf8_lossy(&run.stdout), "42\n");
    }

    let _ = std::fs::remove_file(&src_path);
}

#[test]
fn verifier_soundness_subplace_refs_and_loop_wrap_mut_s1_s2() {
    let rejected_cases = [
        (
            "oob_v7_arr_elem_ref",
            r#"
fn main() -> i64 {
    let mut idx_arr: [usize; 1] = [0];
    let arr: [i64; 3] = [10, 20, 30];
    let p: &mut usize = &mut idx_arr[0];
    *p = 999999;
    println_i64(arr[idx_arr[0]]);
    0
}
"#,
            "index out of bounds",
        ),
        (
            "oob_v8_struct_field_ref",
            r#"
struct BoxIdx { i: usize }
fn main() -> i64 {
    let mut b = BoxIdx { i: 0 };
    let arr: [i64; 3] = [10, 20, 30];
    let p: &mut usize = &mut b.i;
    *p = 999999;
    println_i64(arr[b.i]);
    0
}
"#,
            "index out of bounds",
        ),
        (
            "oob_v5_reborrow_req",
            r#"
fn oob(p: &mut usize) -> i64
    requires { *p == 0 }
{
    let arr: [i64; 3] = [10, 20, 30];
    let q: &mut usize = &mut *p;
    *q = 999999;
    arr[*p]
}
fn main() -> i64 {
    let mut idx: usize = 0;
    println_i64(oob(&mut idx));
    0
}
"#,
            "index out of bounds",
        ),
        (
            "assert_false_v7",
            r#"
fn main() -> i64 {
    let mut idx_arr: [usize; 1] = [0];
    let p: &mut usize = &mut idx_arr[0];
    *p = 1;
    assert { idx_arr[0] == 0 };
    0
}
"#,
            "assertion could not be proved",
        ),
        (
            "oob_v2_while_wrap_mut",
            r#"
struct WrapMut { r: &mut usize }
fn main() -> i64 {
    let arr: [i64; 3] = [10, 20, 30];
    let mut idx: usize = 0;
    let w = WrapMut { r: &mut idx };
    let mut i: i64 = 0;
    while i < 1 {
        *w.r = 999999;
        i = i + 1;
    }
    println_i64(arr[idx]);
    0
}
"#,
            "index out of bounds",
        ),
        (
            "v2_wrap_mut_in_while_assert_stale",
            r#"
struct WrapMut { r: &mut i64 }
fn main() -> i64 {
    let mut x: i64 = 1;
    let w = WrapMut { r: &mut x };
    let mut i: i64 = 0;
    while i < 1 {
        *w.r = 99;
        i = i + 1;
    }
    assert { x == 1 };
    0
}
"#,
            "assertion could not be proved",
        ),
        (
            "wrap_mut_in_for_via_copied_ref",
            r#"
struct WrapMut { r: &mut i64 }
fn main() -> i64 {
    let mut x: i64 = 1;
    let w = WrapMut { r: &mut x };
    for _i in 0..1 {
        let p = w.r;
        *p = 99;
    }
    assert { x == 1 };
    0
}
"#,
            "assertion could not be proved",
        ),
        (
            "wrap_mut_subplace_field_write",
            r#"
struct WrapMut { r: &mut usize }
fn set_big(r: &mut usize) { *r = 999999; }
fn main() -> i64 {
    let arr: [i64; 3] = [10, 20, 30];
    let mut idx_arr: [usize; 1] = [0];
    let w = WrapMut { r: &mut idx_arr[0] };
    set_big(w.r);
    println_i64(arr[idx_arr[0]]);
    0
}
"#,
            "index out of bounds",
        ),
        (
            "subplace_read_through_wrap_mut_after_call",
            r#"
struct WrapMut { r: &mut usize }
fn set_big(r: &mut usize) { *r = 999999; }
fn main() -> i64 {
    let arr: [i64; 3] = [10, 20, 30];
    let mut idx_arr: [usize; 1] = [0];
    let w = WrapMut { r: &mut idx_arr[0] };
    set_big(w.r);
    println_i64(arr[*w.r]);
    0
}
"#,
            "index out of bounds",
        ),
        (
            "rt1_enum_in_struct_while_mut",
            r#"
enum Holder { R(&mut usize), Empty }
struct Outer { h: Holder }
fn main() -> i64 {
    let arr: [i64; 3] = [10, 20, 30];
    let mut idx: usize = 0;
    let o = Outer { h: Holder::R(&mut idx) };
    let mut i: i64 = 0;
    while i < 1 {
        match o.h {
            Holder::R(p) => { *p = 999999; }
            Holder::Empty => {}
        }
        i = i + 1;
    }
    println_i64(arr[idx]);
    0
}
"#,
            "index out of bounds",
        ),
        (
            "rt2_imm_ref_to_struct_wrapping_mut_in_while",
            r#"
struct WrapMut { r: &mut usize }
fn evil(s: &WrapMut) { *s.r = 999999; }
fn main() -> i64 {
    let arr: [i64; 3] = [10, 20, 30];
    let mut idx: usize = 0;
    let w = WrapMut { r: &mut idx };
    let mut i: i64 = 0;
    while i < 1 {
        evil(&w);
        i = i + 1;
    }
    println_i64(arr[idx]);
    0
}
"#,
            "index out of bounds",
        ),
        (
            "array_lit_wrap_mut_in_while",
            r#"
struct WrapMut { r: &mut usize }
fn main() -> i64 {
    let arr: [i64; 3] = [10, 20, 30];
    let mut idx: usize = 0;
    let mut i: i64 = 0;
    while i < 1 {
        let ws = [WrapMut { r: &mut idx }];
        *ws[0].r = 999999;
        i = i + 1;
    }
    println_i64(arr[idx]);
    0
}
"#,
            "index out of bounds",
        ),
        (
            "non_loop_imm_ref_to_struct_wrap_mut_call",
            r#"
struct WrapMut { r: &mut usize }
fn evil(s: &WrapMut) { *s.r = 999999; }
fn main() -> i64 {
    let arr: [i64; 3] = [10, 20, 30];
    let mut idx: usize = 0;
    let w = WrapMut { r: &mut idx };
    evil(&w);
    println_i64(arr[idx]);
    0
}
"#,
            "index out of bounds",
        ),
        (
            "non_loop_by_val_struct_wrap_mut_call",
            r#"
struct WrapMut { r: &mut usize }
fn evil_val(s: WrapMut) { *s.r = 999999; }
fn main() -> i64 {
    let arr: [i64; 3] = [10, 20, 30];
    let mut idx: usize = 0;
    let w = WrapMut { r: &mut idx };
    evil_val(w);
    println_i64(arr[idx]);
    0
}
"#,
            "index out of bounds",
        ),
        (
            "nested_ref_param_in_struct_write_stale",
            r#"
struct WrapMut { r: &mut usize }
fn evil(s: &WrapMut) requires { *s.r == 0 } {
    let arr: [i64; 3] = [10, 20, 30];
    *s.r = 999999;
    println_i64(arr[*s.r]);
}
fn main() -> i64 { 0 }
"#,
            "index out of bounds",
        ),
        (
            "ref_param_wrapped_in_struct_call",
            r#"
struct WrapMut { r: &mut usize }
fn evil(s: &WrapMut) { *s.r = 999999; }
fn caller(p: &mut usize) requires { *p == 0 } {
    let arr: [i64; 3] = [10, 20, 30];
    let w = WrapMut { r: p };
    evil(&w);
    println_i64(arr[*p]);
}
fn main() -> i64 { let mut idx: usize = 0; caller(&mut idx); 0 }
"#,
            "index out of bounds",
        ),
        (
            "arr_lit_direct_mut_ref_outside_while",
            r#"
fn main() -> i64 {
    let arr: [i64; 3] = [10, 20, 30];
    let mut idx: usize = 0;
    let refs: [&mut usize; 1] = [&mut idx];
    *refs[0] = 999999;
    println_i64(arr[idx]);
    0
}
"#,
            "index out of bounds",
        ),
        (
            "arr_repeat_direct_mut_ref_outside_while",
            r#"
fn main() -> i64 {
    let arr: [i64; 3] = [10, 20, 30];
    let mut idx: usize = 0;
    let refs: [&mut usize; 1] = [&mut idx; 1];
    *refs[0] = 999999;
    println_i64(arr[idx]);
    0
}
"#,
            "index out of bounds",
        ),
        (
            "arr_lit_direct_ref_param_outside_while",
            r#"
fn caller(p: &mut usize) requires { *p == 0 } {
    let arr: [i64; 3] = [10, 20, 30];
    let refs: [&mut usize; 1] = [p];
    *refs[0] = 999999;
    println_i64(arr[*p]);
}
fn main() -> i64 { let mut idx: usize = 0; caller(&mut idx); 0 }
"#,
            "index out of bounds",
        ),
    ];

    for (name, src, needle) in rejected_cases {
        let (ok, _, stderr) = check_source_cli(name, src);
        assert!(!ok, "expected {name} to be rejected by verifier");
        assert!(stderr.contains(needle), "{name} stderr: {stderr}");
    }

    // Positive precision: direct inline `&mut stats.anomalies` still preserves exact ensures facts
    let valid_inline_mut = r#"
struct Stats { anomalies: i64, count: i64 }
fn inc(x: &mut i64)
    requires { *x < 100 }
    ensures { *x == old(*x) + 1 }
{
    *x += 1;
}
fn main() -> i64 {
    let mut s = Stats { anomalies: 0, count: 42 };
    inc(&mut s.anomalies);
    assert { s.anomalies == 1 && s.count == 42 };
    let mut idx_arr: [usize; 2] = [0, 1];
    let p: &mut usize = &mut idx_arr[0];
    *p = 2;
    assert { *p == 2 && len(idx_arr) == 2 };
    0
}
"#;
    let (ok, _, stderr) = check_source_cli("valid_inline_mut_s1", valid_inline_mut);
    assert!(ok, "valid inline mut failed: {stderr}");
}

#[test]
fn borrow_reborrow_dangling_aggregates_and_str_uaf_s3_m1_m2a_m3() {
    let rejected_cases = [
        // S3: `&mut *p` reborrow aliasing & call aliasing
        (
            "assert_false_r2_reborrow",
            r#"
fn swap_bad(a: &mut i64, b: &mut i64)
    ensures { *a == 1 && *b == 2 }
{ *a = 1; *b = 2; }
fn main() -> i64 {
    let mut x: i64 = 0;
    let p: &mut i64 = &mut x;
    let r: &mut i64 = &mut *p;
    swap_bad(p, r);
    assert { *p == 1 && *r == 2 };
    0
}
"#,
            "borrow conflict",
        ),
        (
            "r2_reborrow_assert_false",
            r#"
fn swap_bad(a: &mut i64, b: &mut i64)
    ensures { *a == 1 && *b == 2 }
{ *a = 1; *b = 2; }
fn outer(p: &mut i64) -> i64 ensures { result == 1 } {
    let r: &mut i64 = &mut *p;
    swap_bad(p, r);
    *p
}
fn main() -> i64 { let mut x: i64 = 0; println_i64(outer(&mut x)); 0 }
"#,
            "borrow conflict",
        ),
        (
            "d4_reborrow_imm_and_mut",
            r#"
fn main() -> i64 {
    let mut x: i64 = 1;
    let p: &mut i64 = &mut x;
    let q: &i64 = &*p;
    *p = 99;
    println_i64(*q);
    0
}
"#,
            "immutably borrowed by 'q'",
        ),
        (
            "d10_id_call_alias_mut_mut",
            r#"
fn id(p: &mut i64) -> &mut i64 { p }
fn swap_bad(a: &mut i64, b: &mut i64) { *a = 1; *b = 2; }
fn main() -> i64 {
    let mut x: i64 = 0;
    swap_bad(&mut x, id(&mut x));
    0
}
"#,
            "borrow conflict",
        ),
        (
            "r14_arr_elem_via_deref_alias",
            r#"
struct Pair { a: i64, b: i64 }
fn f(a: &mut i64, b: &mut i64) { *a = 1; *b = 2; }
fn test(p: &mut Pair) {
    let q = &mut *p;
    f(&mut p.a, &mut q.a);
}
fn main() -> i64 { let mut s = Pair { a: 0, b: 0 }; test(&mut s); 0 }
"#,
            "mutably borrowed by 'q'",
        ),
        (
            "d13_mut_param_field_alias",
            r#"
struct Pair { a: i64, b: i64 }
struct WrapMut { r: &mut i64 }
fn swap_bad(a: &mut i64, b: &mut i64) { *a = 1; *b = 2; }
fn outer(p: &mut Pair) {
    let w = WrapMut { r: &mut p.a };
    swap_bad(&mut p.a, w.r);
}
fn main() -> i64 { let mut s = Pair { a: 0, b: 0 }; outer(&mut s); 0 }
"#,
            "mutably borrowed by 'w'",
        ),
        (
            "d14_call_mut_two_derefs",
            r#"
struct BoxRef { p: &mut i64 }
fn f(a: &mut i64, b: &mut i64) { *a = 1; *b = 2; }
fn test(r: &mut i64) {
    let x = BoxRef { p: &mut *r };
    f(r, x.p);
}
fn main() -> i64 { let mut v: i64 = 0; test(&mut v); 0 }
"#,
            "borrow conflict",
        ),
        // M1: dangling returns through structs, enums, slices, fields, and `String::as_str()`
        (
            "r7_struct_return_mut_dangling_write",
            r#"
struct WrapMut { r: &mut i64 }
fn bad() -> WrapMut {
    let mut x: i64 = 1;
    WrapMut { r: &mut x }
}
fn main() -> i64 { let _w = bad(); 0 }
"#,
            "dangling reference",
        ),
        (
            "d8_return_struct_dangling_clobbered",
            r#"
struct Wrap { r: &i64 }
fn bad() -> Wrap {
    let x: i64 = 777;
    Wrap { r: &x }
}
fn main() -> i64 { let _w = bad(); 0 }
"#,
            "dangling reference",
        ),
        (
            "r8_return_struct_wrapping_local_arr_slice",
            r#"
struct SliceWrap { s: &[i64] }
fn bad() -> SliceWrap {
    let arr: [i64; 4] = [10, 20, 30, 40];
    SliceWrap { s: &arr }
}
fn main() -> i64 { let _w = bad(); 0 }
"#,
            "dangling reference",
        ),
        (
            "d9_return_enum_dangling",
            r#"
enum Holder { R(&i64), Empty }
fn bad() -> Holder {
    let x: i64 = 55;
    Holder::R(&x)
}
fn main() -> i64 { let _h = bad(); 0 }
"#,
            "dangling reference",
        ),
        (
            "d12_return_struct_field_ref_dangling",
            r#"
struct Wrap { r: &i64 }
fn bad() -> &i64 {
    let x: i64 = 42;
    let w = Wrap { r: &x };
    w.r
}
fn main() -> i64 { let _r = bad(); 0 }
"#,
            "dangling reference",
        ),
        (
            "d7_return_str_from_local_string",
            r#"
use std::string::String;
fn bad() -> str {
    let s = String::from_str("hello world");
    s.as_str()
}
fn main() -> i64 { println_str(bad()); 0 }
"#,
            "dangling reference",
        ),
        (
            "r19_return_str_via_call_passing_local_string",
            r#"
use std::string::String;
fn id_str(s: str) -> str { s }
fn bad() -> str {
    let s = String::from_str("hello world");
    id_str(s.as_str())
}
fn main() -> i64 { println_str(bad()); 0 }
"#,
            "dangling reference",
        ),
        // M3: struct-wrapped borrows enforce `active_borrows`
        (
            "d19_assign_local_while_borrowed_via_struct",
            r#"
struct Wrap { r: &i64 }
fn main() -> i64 {
    let mut x: i64 = 1;
    let w = Wrap { r: &x };
    x = 2;
    println_i64(*w.r);
    0
}
"#,
            "immutably borrowed by 'w'",
        ),
        (
            "d1_d2_two_wrap_mut",
            r#"
struct WrapMut { r: &mut i64 }
fn swap_bad(a: &mut i64, b: &mut i64) { *a = 1; *b = 2; }
fn main() -> i64 {
    let mut x: i64 = 0;
    let w1 = WrapMut { r: &mut x };
    let w2 = WrapMut { r: &mut x };
    swap_bad(w1.r, w2.r);
    0
}
"#,
            "mutably borrowed by 'w1'",
        ),
        // M2(a): `String::as_str()` ties borrow lifetime to `String`
        (
            "r6_string_drop_uaf_simple",
            r#"
use std::string::String;
fn main() -> i64 {
    let mut s = String::from_str("abcd");
    let v: str = s.as_str();
    s.free();
    let _t = String::from_str("WXYZ");
    println_str(v);
    0
}
"#,
            "already borrowed by 'v'",
        ),
        (
            "3n_string_mut_while_borrowed",
            r#"
use std::string::String;
fn main() -> i64 {
    let mut s = String::from_str("hello");
    let view: str = s.as_str();
    let mut i: usize = 0;
    while i < 10 {
        s.push_str("world!");
        i += 1;
    }
    println_str(view);
    0
}
"#,
            "already borrowed by 'view'",
        ),
    ];

    for (name, src, needle) in rejected_cases {
        let (ok, _, stderr) = check_source_cli(name, src);
        assert!(!ok, "expected {name} to fail typeck");
        assert!(
            stderr.contains("error[typeck]") && stderr.contains(needle),
            "{name} stderr: {stderr}"
        );
    }

    // Valid non-overlapping sequential reborrows, NLL `as_str()` release before `free()`,
    // static string literal return, and parameter-derived ref/`str` returns must all pass.
    let valid_cases = r#"
use std::string::String;

struct Wrap { r: &i64 }

fn static_str() -> str { "hello" }
fn param_str(s: &String) -> str { s.as_str() }
fn param_wrap(p: &i64) -> Wrap { Wrap { r: p } }

fn seq_reborrow(p: &mut i64) -> i64 {
    let r = &mut *p;
    *r = 10;
    let q = &mut *p;
    *q = 20;
    *p
}

fn main() -> i64 {
    let mut s = String::from_str("ok");
    let v = s.as_str();
    println_str(v);
    s.free();

    let mut x: i64 = 1;
    let y = seq_reborrow(&mut x);
    let w = param_wrap(&y);
    let hs = static_str();
    let s2 = String::from_str(hs);
    let sv = param_str(&s2);
    println_str(sv);
    println_i64(*w.r);
    0
}
"#;
    let (ok, _, stderr) = check_source_cli("valid_nll_and_reborrows", valid_cases);
    assert!(ok, "valid NLL/reborrow cases failed: {stderr}");
}

#[test]
fn total_termination_call_graph_scc_and_non_total_callees_s4() {
    let rejected_cases = [
        (
            "2a_mutual_total_no_decreases",
            r#"
#[total] fn a(n: i64) -> i64 { b(n) }
#[total] fn b(n: i64) -> i64 { a(n) }
fn main() -> i64 { a(5) }
"#,
            "mutually recursive #[total]",
        ),
        (
            "2b_mutual_total_with_unchanged_decreases",
            r#"
#[total] fn a(n: i64) -> i64 requires { n >= 0 } decreases { n } { b(n) }
#[total] fn b(n: i64) -> i64 requires { n >= 0 } decreases { n } { a(n) }
fn main() -> i64 { a(5) }
"#,
            "does not strictly decrease",
        ),
        (
            "2c_mutual_total_3cycle",
            r#"
#[total] fn a(n: i64) -> i64 { b(n) }
#[total] fn b(n: i64) -> i64 { c(n) }
#[total] fn c(n: i64) -> i64 { a(n) }
fn main() -> i64 { a(5) }
"#,
            "mutually recursive #[total]",
        ),
        (
            "2d_total_calls_non_total_rec",
            r#"
fn loop_forever(n: i64) -> i64 { loop_forever(n) }
#[total] fn caller(n: i64) -> i64 { loop_forever(n) }
fn main() -> i64 { caller(1) }
"#,
            "cannot call non-#[total]",
        ),
        (
            "2e_total_calls_non_total_while",
            r#"
fn spin() -> i64 {
    let mut x: i64 = 0;
    while x == 0 { x = 0; }
    x
}
#[total] fn caller() -> i64 { spin() }
fn main() -> i64 { caller() }
"#,
            "cannot call non-#[total]",
        ),
        (
            "2f_mutual_methods_total",
            r#"
struct S { v: i64 }
impl S {
    #[total] fn a(&self) -> i64 { self.b() }
    #[total] fn b(&self) -> i64 { self.a() }
}
fn main() -> i64 { let s = S { v: 1 }; s.a() }
"#,
            "mutually recursive #[total]",
        ),
        (
            "2g_mutual_generics_total",
            r#"
#[total] fn ga<T>(x: T) -> i64 { gb(x) }
#[total] fn gb<T>(x: T) -> i64 { ga(x) }
fn main() -> i64 { ga(1) }
"#,
            "mutually recursive #[total]",
        ),
        (
            "2i_mutual_total_decreasing_one_way",
            r#"
#[total] fn a(n: i64) -> i64 requires { n >= 0 } decreases { n } {
    if n == 0 { 0 } else { b(n - 1) }
}
#[total] fn b(n: i64) -> i64 requires { n >= 0 } decreases { n } { a(n) }
fn main() -> i64 { a(5) }
"#,
            "does not strictly decrease",
        ),
        (
            "mutual_total_decreases_arity_mismatch",
            r#"
#[total] fn a(n: i64, m: i64) -> i64 requires { n >= 0 && m >= 0 } decreases { n } decreases { m } {
    if n == 0 || m == 0 { 0 } else { b(n - 1, m - 1) }
}
#[total] fn b(n: i64, m: i64) -> i64 requires { n >= 0 && m >= 0 } decreases { n } {
    if n == 0 { 0 } else { a(n - 1, m) }
}
fn main() -> i64 { a(3, 3) }
"#,
            "same number of 'decreases' clauses",
        ),
    ];

    for (name, src, needle) in rejected_cases {
        let (ok, _, stderr) = check_source_cli(name, src);
        assert!(!ok, "expected {name} to be rejected");
        assert!(stderr.contains(needle), "{name} stderr: {stderr}");
    }

    // Valid strictly decreasing mutual recursion must verify and run natively
    let valid_mutual = r#"
#[total]
fn is_even(n: i64) -> bool
    requires { n >= 0 }
    decreases { n }
{
    if n == 0 { true } else { is_odd(n - 1) }
}

#[total]
fn is_odd(n: i64) -> bool
    requires { n >= 0 }
    decreases { n }
{
    if n == 0 { false } else { is_even(n - 1) }
}

fn main() -> i64 {
    println_bool(is_even(10));
    println_bool(is_odd(10));
    println_bool(is_odd(9));
    0
}
"#;
    let (code, stdout, stderr) = run_source_native("valid_mutual_total", valid_mutual, false, true);
    assert_eq!(code, 0, "stderr: {stderr}");
    assert_eq!(stdout, "true\nfalse\ntrue\n");
}

#[test]
fn certificate_honesty_for_unsafe_blocks_and_extern_c_contracts_s5() {
    let emit_cert = |name: &str, src: &str| -> (String, String) {
        let src_path = unique_tmp(name, "rt");
        let cert_path = unique_tmp(&format!("{name}_cert"), "json");
        std::fs::write(&src_path, src).expect("write src");
        let out = Command::new(rattlec_bin())
            .arg("check")
            .arg("--emit-cert")
            .arg(&cert_path)
            .arg(&src_path)
            .output()
            .expect("run rattlec check --emit-cert");
        let _ = std::fs::remove_file(&src_path);
        assert!(
            out.status.success(),
            "{name} check failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let cert = std::fs::read_to_string(&cert_path).expect("read cert");
        let _ = std::fs::remove_file(&cert_path);
        (String::from_utf8_lossy(&out.stdout).into_owned(), cert)
    };

    // 1. Unchecked non-std `extern "C"` `ensures` contract must surface in `trusted_assumptions`
    //    and downgrade both function & overall status to `proved_with_assumptions`.
    let ffi_bogus = r#"
extern "C" {
    fn abs(x: i32) -> i32
        ensures { result == 1 && result == 2 };
}
fn boom() -> i32 {
    let r = unsafe { abs(-5) };
    assert { false };
    r
}
fn main() -> i64 { println_i64(boom() as i64); 0 }
"#;
    let (stdout, cert) = emit_cert("r20_extern_c_contract", ffi_bogus);
    assert!(
        stdout.contains("! trusted assumption (unsafe): extern fn abs ensures:"),
        "stdout:\n{stdout}"
    );
    assert!(stdout.contains("! unsafe block(s): 1"), "stdout:\n{stdout}");
    assert!(
        cert.contains("\"schema_version\": \"1.1\""),
        "cert:\n{cert}"
    );
    assert!(
        cert.contains("\"status\": \"proved_with_assumptions\""),
        "cert:\n{cert}"
    );
    assert!(
        cert.contains("\"trusted_assumptions_count\": 1"),
        "cert:\n{cert}"
    );
    assert!(
        cert.contains("\"user_unsafe_blocks_count\": 1"),
        "cert:\n{cert}"
    );
    assert!(cert.contains("\"unsafe_blocks\": 1"), "cert:\n{cert}");
    assert!(
        cert.contains("extern fn abs ensures:"),
        "missing FFI ensures contract in cert:\n{cert}"
    );

    // 2. Bare `unsafe { ... }` block (no `assume`, no `extern`) must NOT report `"status": "proved"`.
    let bare_unsafe = r#"
fn main() -> i64 {
    let x: i64 = unsafe {
        let y: i64 = 1 + 1;
        y
    };
    println_i64(x);
    0
}
"#;
    let (stdout, cert) = emit_cert("6b_unsafe_block_only", bare_unsafe);
    assert!(stdout.contains("! unsafe block(s): 1"), "stdout:\n{stdout}");
    assert!(
        cert.contains("\"status\": \"proved_with_assumptions\""),
        "cert:\n{cert}"
    );
    assert!(
        cert.contains("\"user_unsafe_blocks_count\": 1"),
        "cert:\n{cert}"
    );
    assert!(cert.contains("\"unsafe_blocks\": 1"), "cert:\n{cert}");

    // 3. Pure Rattle using `std::*` (including `std::string` & `std::process::exit`) stays `"proved"`.
    let pure_std = r#"
use std::string::String;
use std::process::exit;
fn main() {
    let mut s = String::from_str("ok");
    println_str(s.as_str());
    s.free();
    exit(0);
}
"#;
    let (_, cert) = emit_cert("pure_std_proved", pure_std);
    assert!(cert.contains("\"status\": \"proved\""), "cert:\n{cert}");
    assert!(
        cert.contains("\"trusted_assumptions_count\": 0"),
        "cert:\n{cert}"
    );
    assert!(
        cert.contains("\"user_unsafe_blocks_count\": 0"),
        "cert:\n{cert}"
    );
}
