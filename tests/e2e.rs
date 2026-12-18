use std::path::{Path, PathBuf};
use std::process::Command;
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

fn run_source_native(name: &str, source: &str, unproved: bool) -> (i32, String, String) {
    let src_path = unique_tmp(name, "rt");
    std::fs::write(&src_path, source).expect("write temp .rt file");
    let mut cmd = Command::new(rattlec_bin());
    cmd.arg("run");
    if unproved {
        cmd.arg("--unproved");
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

fn run_example(rel_path: &str) -> (i32, String, String) {
    let path = manifest_dir().join(rel_path);
    let output = Command::new(rattlec_bin())
        .arg("run")
        .arg("--verbose")
        .arg(&path)
        .output()
        .expect("invoke rattlec run on example");
    (
        output.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

#[test]
fn examples_verify_and_run_natively() {
    let (code, stdout, stderr) = run_example("examples/vec_at.rt");
    assert_eq!(code, 0, "stderr: {stderr}");
    assert_eq!(stdout, "view.at(2) = 30\nsafe_pair_sum(1, 4) = 70\n");
    assert!(
        stderr.contains("3 bounds checks eliminated"),
        "stderr: {stderr}"
    );

    let (code, stdout, stderr) = run_example("examples/binary_search.rt");
    assert_eq!(code, 0, "stderr: {stderr}");
    assert_eq!(stdout, "5\n0\n7\n-1\n");
    assert!(
        stderr.contains("1 bounds checks eliminated"),
        "stderr: {stderr}"
    );
    assert!(
        stderr.contains("1 div-by-zero checks eliminated"),
        "stderr: {stderr}"
    );

    let (code, stdout, stderr) = run_example("examples/stats_slice.rt");
    assert_eq!(code, 0, "stderr: {stderr}");
    assert_eq!(stdout, "-4\n18\n30\n");

    let (code, stdout, stderr) = run_example("examples/fib_total.rt");
    assert_eq!(code, 0, "stderr: {stderr}");
    assert_eq!(stdout, "55\n55\ntrue\n");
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
            };
            let artifact = build_executable(&source, &obj_path, &opts, true).unwrap_or_else(|d| {
                panic!("failed {rel} for {target}:\n{}", d.render(rel, &source))
            });
            assert!(
                obj_path.exists() && std::fs::metadata(&obj_path).unwrap().len() > 0,
                "missing object file for {target}"
            );
            let _ = std::fs::remove_file(&obj_path);

            // For indexed examples, confirm verified assembly eliminates bounds check calls in user code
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

    // On macOS, also verify full x86_64-apple-darwin executable linking works end-to-end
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
            },
            false,
        )
        .expect("link x86_64-apple-darwin executable");
        assert!(exe.exists());
        let _ = std::fs::remove_file(&exe);
    }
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
    // 600 * 8 = 4800 bytes > 4095, exercising ARM64 large frame offsets and large sp adjustment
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

    let (code, stdout, stderr) = run_source_native("large_frame_abi", source, false);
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
        self.value = self.value + delta;
    }
}

#[total]
fn add_in_place(x: &mut i64, d: i64)
    requires { d >= 0 }
    ensures { *x == old(*x) + d }
{
    *x = *x + d;
}

fn main() {
    let mut c = Counter { value: 10 };
    c.inc(5);
    assert { c.value == 15 };

    let mut n: i64 = 100;
    add_in_place(&mut n, 23);
    assert { n == 123 };

    // Test i64::MIN formatting, bitwise ops, signed/unsigned division & remainder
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

    let (code, stdout, stderr) = run_source_native("extremes_and_old", source, false);
    assert_eq!(code, 0, "stderr: {stderr}");
    assert_eq!(
        stdout,
        "-9223372036854775808\n15\n123\n304\n-3\n-2\n142\n6\n"
    );
}

#[test]
fn verifier_rejects_invalid_programs_and_unproved_panics_safely() {
    // 1. Out-of-bounds example rejected at compile time
    let fail_bounds =
        std::fs::read_to_string(manifest_dir().join("examples/fail_bounds.rt")).unwrap();
    let (ok, _, stderr) = check_source_cli("fail_bounds", &fail_bounds);
    assert!(!ok, "expected fail_bounds.rt to fail verification");
    assert!(stderr.contains("index out of bounds"), "stderr: {stderr}");

    // 2. Running fail_bounds.rt with --unproved traps safely with exit code 101
    let (code, _, stderr) = run_source_native("fail_bounds_run", &fail_bounds, true);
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
    let (code, _, stderr) = run_source_native("bad_div_run", div_zero, true);
    assert_eq!(
        code, 102,
        "expected divzero panic exit 102, stderr: {stderr}"
    );
    assert!(stderr.contains("division by zero"), "stderr: {stderr}");

    // 4. Violated postcondition rejected
    let bad_ensures = r#"
fn inc_bug(x: i64) -> i64
    ensures { result > x }
{
    x - 1
}
"#;
    let (ok, _, stderr) = check_source_cli("bad_ensures", bad_ensures);
    assert!(!ok);
    assert!(stderr.contains("postcondition"), "stderr: {stderr}");

    // 5. Violated callee precondition rejected
    let bad_call = r#"
fn need_pos(x: i64) -> i64
    requires { x > 0 }
{
    x
}
fn main() {
    let _v = need_pos(0);
}
"#;
    let (ok, _, stderr) = check_source_cli("bad_call", bad_call);
    assert!(!ok);
    assert!(stderr.contains("precondition"), "stderr: {stderr}");

    // 6. Non-decreasing #[total] recursion rejected
    let bad_rec = r#"
#[total]
fn infinite(n: i64) -> i64
    requires { n >= 0 }
    decreases { n }
{
    infinite(n + 1)
}
"#;
    let (ok, _, stderr) = check_source_cli("bad_rec", bad_rec);
    assert!(!ok);
    assert!(
        stderr.contains("does not strictly decrease"),
        "stderr: {stderr}"
    );

    // 7. `assume` outside `unsafe` rejected by typeck
    let bad_assume = r#"
fn cheat(x: i64) -> i64 {
    assume { x > 0 };
    x
}
"#;
    let (ok, _, stderr) = check_source_cli("bad_assume", bad_assume);
    assert!(!ok);
    assert!(
        stderr.contains("only allowed inside an 'unsafe"),
        "stderr: {stderr}"
    );

    // 8. Mutable borrow aliasing rejected by typeck
    let bad_alias = r#"
fn swap_like(a: &mut i64, b: &mut i64) {
    *a = *b;
}
fn main() {
    let mut x: i64 = 1;
    swap_like(&mut x, &mut x);
}
"#;
    let (ok, _, stderr) = check_source_cli("bad_alias", bad_alias);
    assert!(!ok);
    assert!(stderr.contains("borrow conflict"), "stderr: {stderr}");
}

#[test]
fn unsafe_assume_is_explicitly_audited_and_emit_mir_works() {
    let source = r#"
fn trusted_div(a: i64, b: i64) -> i64 {
    unsafe {
        assume { b != 0 };
    }
    a / b
}

fn main() {
    println_i64(trusted_div(84, 2));
}
"#;

    let (ok, stdout, stderr) = check_source_cli("unsafe_audit", source);
    assert!(ok, "stderr: {stderr}");
    assert!(
        stdout.contains("trusted assumption (unsafe): b != 0"),
        "expected audited assumption in report, got:\n{stdout}"
    );

    let (code, run_out, run_err) = run_source_native("unsafe_audit_run", source, false);
    assert_eq!(code, 0, "stderr: {run_err}");
    assert_eq!(run_out, "42\n");

    // Verify emit-mir compiles and dumps cleanly
    let art = compile_source(
        source,
        &CompileOptions {
            target: Target::AARCH64_DARWIN,
            unproved: false,
        },
    )
    .expect("compile_source");
    let mir_dump = art.cfg.dump();
    assert!(mir_dump.contains("fn trusted_div"));
    assert!(!mir_dump.contains("div_zero_check"));
}

#[test]
fn soundness_and_control_flow_regressions() {
    // 1. Casting negative i64 to usize must be rejected (cannot inject false `x < 0 && x >= 0`)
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
    assert!(
        !ok,
        "expected negative i64 -> usize cast to fail verification"
    );
    assert!(stderr.contains("non-negative"), "stderr: {stderr}");

    // 2. Passing `&mut s.field` must havoc the field and apply callee `ensures`
    let mut_field_stale = r#"
struct BoxVal { v: i64 }
fn bump(x: &mut i64)
    ensures { *x == old(*x) + 1 }
{
    *x = *x + 1;
}
fn bad_stale_field() {
    let mut b = BoxVal { v: 10 };
    bump(&mut b.v);
    assert { b.v == 10 };
}
"#;
    let (ok, _, _) = check_source_cli("mut_field_stale", mut_field_stale);
    assert!(
        !ok,
        "stale field assertion after &mut s.field call must fail"
    );

    let mut_field_ok = r#"
struct BoxVal { v: i64 }
fn bump(x: &mut i64)
    ensures { *x == old(*x) + 1 }
{
    *x = *x + 1;
}
fn abs_ret(x: i64) -> i64
    ensures { result >= 0 }
{
    if x < 0 {
        return -x;
    } else {
        return x;
    }
}
fn main() {
    let mut b = BoxVal { v: 10 };
    bump(&mut b.v);
    assert { b.v == 11 };
    let a = abs_ret(-7);
    let idx: usize = a as usize;
    println_i64(b.v);
    println_usize(idx);
}
"#;
    let (code, stdout, stderr) = run_source_native("mut_field_and_abs_ret", mut_field_ok, false);
    assert_eq!(code, 0, "stderr: {stderr}");
    assert_eq!(stdout, "11\n7\n");

    // 3. Nested `&mut` call inside a loop's compound expression must havoc the variable
    let loop_nested_mut = r#"
fn step(x: &mut i64) -> i64 {
    *x = *x + 1;
    *x
}
fn bad_loop_mut() {
    let mut x: i64 = 0;
    let mut i: i64 = 0;
    while i < 3
        invariant { i >= 0 && i <= 3 }
    {
        let _y = step(&mut x) + 1;
        i = i + 1;
    }
    assert { x == 0 };
}
"#;
    let (ok, _, _) = check_source_cli("loop_nested_mut", loop_nested_mut);
    assert!(!ok, "nested &mut call in loop must havoc x");

    // 4. Indexing local large array should not copy the array into temps
    let large_arr_reads = r#"
fn main() {
    let a: [i64; 500] = [1; 500];
    let s = a[0] + a[100] + a[200] + a[300] + a[499];
    println_i64(s);
}
"#;
    let art = compile_source(
        large_arr_reads,
        &CompileOptions {
            target: Target::AARCH64_DARWIN,
            unproved: false,
        },
    )
    .expect("compile large array reads");
    assert!(
        art.cfg.functions[0].total_slots < 1100,
        "expected zero-copy indexing of local array, got {} frame slots",
        art.cfg.functions[0].total_slots
    );
}
