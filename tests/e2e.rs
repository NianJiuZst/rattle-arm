use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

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
    assert!(cert_json.contains("\"schema_version\": \"1.0\""));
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
    let messy =
        "fn   add(x:i64,y:i64)->i64 requires{x>=0} ensures{result>=y}{let mut z:i64=x;z+=y;z}\n";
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

    let good_doc = "fn double(x: i64) -> i64 ensures { result == x + x } { x + x }";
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
        requires { delta > 0 }
        ensures { self.value == old(self.value) + delta }
    {
        self.value += delta;
    }
}

#[total]
fn add_in_place(x: &mut i64, d: i64)
    requires { d >= 0 }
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
