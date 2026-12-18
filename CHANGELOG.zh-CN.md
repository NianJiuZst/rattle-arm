# 变更日志

本文档记录 **Rattle-ARM (`rattlec`)** 的所有重要变更。

## [未发布]

### 新增
- **LSP 跳转定义与代码补全（`src/lsp.rs`、`src/stdlib.rs`、`tests/lsp_e2e.rs`）**：
  - 新增 `definitionProvider: true`（`textDocument/definition`），支持同文件与跨模块（外部 `.rt` 文件）的函数、结构体、枚举、变体、常量、`impl` 方法、模块及 `use` 导入跳转。
  - 新增 `completionProvider`（`textDocument/completion`，触发字符 `[".", ":"]`），提供关键字、基础类型、内建函数、当前作用域符号、全部 13 个 `std::*` 模块与解析后的公开导出、枚举变体/关联函数，以及基于接收者类型的 `.` 字段与方法补全（编辑中途语法未闭合时自动回退至 `last_good_ast`）。
- **`rattlec test --filter <pattern>` 与全部 7 个应用 CI（`src/main.rs`、`src/lib.rs`、`src/mir.rs`、`.github/workflows/ci.yml`、`tests/cli_e2e.rs`）**：
  - 为 `rattlec test` 新增子串过滤 `--filter <pattern>`（保留既有公共 API 兼容性，新增 `compile_test_runner_filtered` / `build_test_executable_filtered`，匹配 0 项时清晰提示并正常退出 `0`）。
  - 在 `.github/workflows/ci.yml` 中接入全部 7 个已验证应用（`csv_stats`、`expr_lang`、`http_server`、`json_tool`、`kv_store`、`rattle_lint`、`text_diff`），在 3 平台矩阵上原生运行。
- **字节字面量（`u8`）（`src/lexer.rs`、`src/ast.rs`、`src/parser.rs`、`src/module.rs`、`src/generics.rs`、`src/typeck.rs`、`src/fmt.rs`）**：
  - 新增严格 `u8` 类型的字节字面量（`b'a'`、`\n`、`\r`、`\t`、`\0`、`\\`、`\'`、`"`、`\"` 与 `\xNN` 十六进制转义），支持 `const`、运行时表达式、`match` 模式、`for` 区间推导与契约，并在 `rattlec fmt` 中规范输出 `b'...'` 且修复注释扫描器遇到 `b'"'` 的边界。
  - 直接降级到既有 `MirExprKind::UsizeLit` / `MirPattern::UsizeLit`（无需改动 MIR/验证器/优化器/后端）；在词法阶段拒绝空、多字符、非 ASCII、未转义控制字符、非法转义、不完整 `\x` 及未闭合字面量。
- **标准库补全与 `std::time` 模块（`src/stdlib.rs`、`src/codegen/runtime_c.rs`、`src/module.rs`）**：
  - `std::string`：新增 `str_eq`、`String::{starts_with, ends_with, find_byte, push_usize}`（底层 `__rt_usize_format`）、`parse_i64`（可选前导 `+`/`-`，严格校验 `i64::MIN`/`i64::MAX` 溢出）及严格纯数字 `parse_usize`（校验 `u64::MAX` 溢出），保留既有 `String::eq_str`。
  - `std::math`：新增 `#[total]` 已验证函数 `checked_add_i64`、`checked_sub_i64`、`checked_mul_i64`（覆盖全部符号象限及 `i64::MIN * -1`）、`saturating_add_i64`、`saturating_sub_i64`、`checked_add_usize` 与 `checked_sub_usize`（0 `assume`）。
  - `std::env`：新增 `var(name: str) -> Option<String>` 别名并保留既有 `get_var`。
  - `std::time`（第 13 个标准库模块）：新增 `monotonic_ms() -> i64`（`clock_gettime(CLOCK_MONOTONIC, ...)`）与 `sleep_ms(ms: i64)`（带 `EINTR` 重试的 `nanosleep`，`ms <= 0` 为安全空操作）。
- **CI 跨平台 Release 与真实应用回归矩阵（`.github/workflows/ci.yml`）**：
  - 在 `ubuntu-latest`、`ubuntu-24.04-arm` 与 `macos-15` 上新增 `cargo test --release -- --nocapture`、`cargo build --release`，并原生执行全部 5 个已验证应用的 `apps/*/run_tests.sh` 差分测试套。

### 修复
- **验证器、借用检查器、`#[total]` 终止性与证书深度加固（`src/verifier.rs`、`src/typeck.rs`、`src/cert.rs`）**：
  - 引入 `SymVal::RefSubPlace` 追踪子位置可变引用根对象，并在循环、`match`、数组（`ArrayLit`/`ArrayRepeat`）、`&WrapMut`/`WrapMut` 函数调用及聚合体包裹 `RefParam` 中传递性 havoc 嵌套 `&mut` 目标，彻底封堵无需 `unsafe` 即可触发越界 `SIGSEGV` 的验证器漏洞（`S1`、`S2`）。
  - 修复 `&mut *p` 重借用别名冲突（`S3`），递归拒绝通过结构体、枚举、数组及局部衍生 `str` 返回悬垂引用（`M1`），并为聚合体包裹借用（`M3`）与 `String::as_str()` 堆 UAF（`M2(a)`）补齐含词法 NLL 释放的活跃借用检查。
  - 在 `typeck.rs` 与 `verifier.rs` 中基于 Tarjan 强连通分量（SCC）强制校验 `#[total]` 调用闭包与递归下降度量，拒绝无严格下降 `decreases` 的互递归及 `#[total]` 调用非 `#[total]` 函数，同时支持已证明严格下降的合法互递归（`S4`）。
  - 在验证报告与 JSON 证书（`schema_version: "1.1"`）中显式暴露非 `std::*` 的 `unsafe_blocks`（`summary.user_unsafe_blocks_count`）及用户 `extern "C"` 未验证 `ensures` 契约，并将其状态标记为 `"proved_with_assumptions"`，杜绝静默上报 `"proved"`（`S5`）。
- **`rattlec fmt` 注释与空行保留（`src/fmt.rs`）**：
  - 使用基于 `Span` 的 `TriviaCursor` 替代仅保留文件头注释的实现，幂等保留文件头、前置、行尾、契约/函数体之间、`else` 前、`match` 分支、嵌套 `/* ... */` 块注释、空块及文件末尾注释，并保留有意空行（连续 2 个及以上空行折叠为 1 个）（`#D6`）。
- **短路 `&&` / `||` 右侧状态与控制流可靠性修复（`src/verifier.rs`）**：
  - 抽取 `verify_short_circuit`，按 `if lhs { rhs } else { false }` / `if lhs { true } else { rhs }` 精确守卫并保留右侧路径事实（修复 `if a < v.len() && b < v.len() { v.at(b) }`），通过穷尽式 `merge_sym_val` 合并右侧局部与引用修改（封堵 `if flag && set_one(p) {}` 虚假证明 `ensures { *p == 0 }` 的漏洞），跳过不可达右侧分支并正确处理右侧 `return`/`break`/`continue`（`#D13`）。
- **Linux `fsync` 兼容性修复（`src/codegen/runtime_c.rs`）**：
  - 在 `rt_fs_write_mode` 中允许 `fsync(fd)` 在非普通文件上返回 `EINVAL`/`ENOTSUP`，确保写入 `/dev/null` 或管道正常成功，同时对真实 I/O 错误继续返回失败。
- **CLI `BrokenPipe` 优雅退出（`src/main.rs`）**：
  - 新增 `write_stdout` 忽略 `io::ErrorKind::BrokenPipe`，避免 `check`/`build`/`emit-mir`/`emit-asm`/帮助输出在下游提前关闭管道时触发 panic（`#D12`）。
- **块结尾控制流语句边界修复（`src/parser.rs`）**：
  - 在 `parse_block` 语句位置遇 `}` 结束的 `if`/`match`/块表达式后立即结束语句，不再将下一句前导 `*` 误解析为二元乘法，修复 `if flag { break; } *x = 0;` 与 `if flag { r = &b; } *r`，并保留括号与表达式位置语义（`#D9`）。
- **`ensures` 内 `result` 字段方法调用与字段可见性强制（`src/typeck.rs`、`src/ast.rs`、`src/module.rs`、`src/generics.rs`、`src/mir.rs`）**：
  - 允许在 `ensures` 中直接对 `result` 与 `result.<field>` 调用只读纯方法而无需可寻址左值。
  - 在模块展平与泛型单态化全链路透传 `def_module`，对跨模块字段读、写与结构体字面量强制校验 `FieldDef.is_pub`（`#D10`）。
- **子命令帮助与 C 可链接目标文件输出（`src/main.rs`、`src/lib.rs`）**：
  - 为全部 10 个 CLI 子命令新增 `--help`/`-h`（退出码 `0`）（`#D8`）。
  - 为 `rattlec build --obj` 与 `emit-asm` 新增 `--no-main`（`compile_source_no_main`、`build_object_no_main`），省略 C `main` 与 `__rt_init_args`，便于外部 C 测试驱动链接 `rt_fn_<name>`（`#D7`）。
- **契约纯函数求值与 `__opaque` 可靠性修复（`src/typeck.rs`、`src/verifier.rs`）**：
  - 移除 `eval_spec_val` 中将所有调用降级为 `Term::Uninterp(name, args.as_int())` 的不健全逻辑（此前将非整数参数折叠为 `__opaque`，导致 `ensures { a.len() == b.len() }` 被虚假证明且 `requires { n <= s.len() }` 失效）；改为受深度限制的纯单表达式内联（`MAX_SPEC_CALL_DEPTH = 8`），要求被调用方无 `requires`、无 `&mut` 参数、非 unit 返回、无语句且不含回绕整数运算。
  - 在类型检查阶段拒绝契约中的 `&mut` 与 unit 返回调用；支持契约内 `MirExprKind::AddrOf` 并在进入被调用方 `LocalId` 空间前先解引用调用方 `RefLocal`；消除契约内 `__deref`/`__field`/`__arr`/`__len` 占位符静默混同。
- **穷尽式 `merge_sym_val` 与引用合并（`src/verifier.rs`）**：
  - 移除 `merge_sym_val` 的 `_ => then_v.clone()` 兜底分支（此前在 `If`/`Match` 中直接丢弃 `else` 分支上的 `RefParam`/`RefLocal`，导致 `if flag { *p = 0; } ensures { *p == 0 }` 被虚假证明且单边 `if` 后丢失 `b.len == n`）。现改为递归合并同名 `RefParam`、保留同目标 `RefLocal`，遇到不匹配形态时干净 havoc 或报错。
- **`while` 循环 `break` 状态合并（`src/verifier.rs`）**：
  - 将 `break;` 退出时无条件 havoc 差异局部变量替换为单一 `exit_tag` 选择器（`0..=k`，正常退出不可达时为 `1..=k`；`k > 8` 回退 havoc），在不错误重假设循环不变式的前提下完整保留调用后与不变式事实。
- **跨模块诊断源文件定位（`src/span.rs`、`src/lexer.rs`、`src/parser.rs`、`src/module.rs`、`src/lib.rs`、`src/lsp.rs`、`src/generics.rs`）**：
  - 新增 `SourceMap`、`Span.file_id` 与装箱 `Diagnostic.source`，在 `module`/`lib` 边界按定义文件解析外部 `.rt` 与 `<std::*>` 源码，使 CLI 报错与 `--emit-cert` 准确输出定义文件、行号与代码片段（LSP 不再将跨模块行号误映射到当前文档）。
- **整数溢出验证可靠性（`src/verifier.rs`、`src/solver.rs`、`src/typeck.rs`）**：
  - 正式明确全部 5 种整数类型（`i64`、`i32`、`usize`、`u32`、`u8`）在运行时采用确定性定宽**二进制补码回绕算术**（规范/契约表达式在无界数学整数 `Z` 中求值）。
  - 将验证器位宽界（`int_width_bounds`、`wrap_int_const`、`push_int_bounds`、`narrow_int_result` 与数组读取 `term_to_symval`）扩展到 `i64` 与 `usize`，彻底修复 `fn increment(x: i64) -> i64 ensures { result > x } { x + 1 }`、`x - 1`、`x * 2`、`-x`、`usize` 回绕以及 `usize as i64` 截断的虚假验证漏洞。
  - 在契约中保留隐式混合整数比较与取负的精确数学 `Z` 语义，并在 `eval_spec_val` 中健全处理显式符号转换。
  - 将 `src/solver.rs` 中 `Term::{add,sub,neg,mul}` 的 `i128::saturating_*` 替换为 `checked_*`（并补齐 `div`/`rem` 检查折叠）；将 `src/typeck.rs` 中 `eval_const_expr` 的 `wrapping_neg()` 替换为检查取负并补齐 `i32`/`u32`/`u8`/`f64`/`bool` 二元常量运算。
  - 将 `while` 循环退出与终止步条件改为按运行时定宽回绕语义求值（`verify_expr` + 条件求值后快照），不再在无界数学整数 `Z` 中调用 `eval_spec_bool`，封堵 `i64`、`i32`、`u8` 与 `usize` 上的虚假退出/`decreases` 证明漏洞，并保存/恢复 `self.summary` 避免重复计数。
- **大型验证函数求解器可扩展性修复（`src/solver.rs`）**：
  - 在 `prove_goal` 中新增健全的合取核快路径，避免将无关 `Or`/`Implies` 前提展开为 DNF。
  - 在 `fourier_motzkin_unsat` 中新增按共享变量划分的连通分量分解（`split_ineq_components`），避免 48 个以上无关定宽变量界（`0 <= v <= u64::MAX`）耗尽 `MAX_ELIM_STEPS`。
- **跨后端有符号除法语义一致性（`src/codegen/x86_64.rs`、`src/opt.rs`）**：
  - 在 x86-64 `idivq` 前增加 `i64::MIN / -1` 与 `i64::MIN % -1` 保护（分别返回 `i64::MIN` 与 `0`，避免触发 `SIGFPE`），与 ARM64 `sdiv`/`msub` 及 `-O` 常量折叠保持完全一致。
- **标准库、脚手架与示例契约（`src/stdlib.rs`、`src/project.rs`、`examples/`）**：
  - 为 `std::math::abs_i64` 增加 `requires { x > -9223372036854775808 }`，并使 `std::math::checked_div_i64` 在 `(i64::MIN, -1)` 时返回 `OptionI64::None`。
  - 在 `Vec::push`、`String::push_byte` 与 `String::push_str` 中防护 `usize::MAX` 回绕，并将后置条件收紧为健全的蕴含式。
  - 修复 `rattlec new` 脚手架中的 `bounded_add` 溢出漏洞、`examples/verified_pkg/src/algo.rt` 中 `safe_average` 的 `n > i64::MAX` 转换问题，以及 `examples/vec_at.rt` 与 `examples/fib_total.rt` 的不健全后置条件。
- **文档与除零退出码修正（`docs/LANGUAGE_GUIDE.md`、`docs/ARCHITECTURE.md`）**：
  - 将文档中运行时整数除零 panic 退出码由 `101` 修正为与 ARM64/x86-64 后端一致的 `102`。

### 新增
- **`std::net` 超时、二进制读写与 `listen` Backlog 升级（`src/stdlib.rs`、`src/codegen/runtime_c.rs`）**：
  - 新增 `TcpListener::set_accept_timeout_ms`（基于 POSIX `poll(2)`，兼容 macOS/BSD 与 Linux）、`TcpStream::{set_read_timeout_ms, set_write_timeout_ms, write_bytes, read_bytes}`（干净 EOF 返回 `Some(空 Vec)`，超时或错误返回 `None`），并将 `listen` backlog 由 `16` 提升至 `128`。
- **持久化二进制 `std::fs` 与字符串/Vec 辅助接口（`src/stdlib.rs`、`src/codegen/runtime_c.rs`）**：
  - 新增 `std::string::str_byte_at`、`String::push_str` 底层 `__rt_memcpy_at`（含偏移溢出检查）、`Vec::from_raw_parts`（`requires { len <= cap }`）、`Vec::as_ptr` 与持久化 `std::fs::{append_string, write_bytes, append_bytes, read_bytes, rename}`（校验 `fwrite`/`fflush`/`fsync`/`fclose`，安全支持 0 字节创建与读取）。
- **`std::process::exit(code: i32)`（`src/stdlib.rs`、`src/codegen/runtime_c.rs`、`src/module.rs`）**：
  - 新增第 12 个标准库模块 `std::process`，底层通过 `__rt_exit` 退出并附带 `ensures { false }`，使应用无需手写 `extern "C"` / `unsafe` 即可返回非零退出码并在验证中消除 `exit(...)` 后的不可达分支。
- **分组 `use` 导入（`src/ast.rs`、`src/parser.rs`、`src/module.rs`、`src/fmt.rs`）**：
  - 实现 `use path::{A, B as C, *};`（含 `use std::{option, math};`、尾随逗号、空组/别名合法性校验以及 `rattlec fmt` 原样保留），修复 `README.md`、`README.zh-CN.md` 与 `docs/LANGUAGE_GUIDE.md` 示例。
  - 新增 `tests/readme_examples.rs`，自动提取并验证/运行 `README.md` 与 `README.zh-CN.md` 中全部 Rattle 代码块（默认与 `-O` 双模式）。
- **验证证书 v1.1 状态审计（`src/cert.rs`、`src/verifier.rs`、`src/main.rs`）**：
  - 新增 `verification_mode`、`arithmetic_semantics`、顶层与函数级 `status`（`proved`、`proved_with_assumptions`、`runtime_checked`、`unprovable`），支持 `--unproved` 与验证失败（含 `error`）时导出证书，并在 `VerificationReport::render()` 函数级输出中补充 `div_checks_eliminated`。

## [0.3.0] - 2026-12-19

### 新增
- **泛型与 AST 单态化（`src/generics.rs`）**：
  - 支持泛型 `struct`、`enum`、`impl` 与 `fn` 定义及 turbofish 语法（`Type::<T>::method`、`fn::<T>(...)`）。
  - 在模块解析与类型检查之间接入按需不动点工作表驱动的单态化 Pass（`module::resolve_program` -> `generics::monomorphize` -> `typeck::check_and_lower`），生成确定性修饰符号（如 `Option__i64`、`Pair__i64__bool`），并设置实例化上限与深度保护（`MAX_INSTANTIATIONS = 2048`、`MAX_TYPE_DEPTH = 32`）。
  - 保留内建参数化指针 `HeapPtr<T>` 与泛型堆内建函数供类型检查和紧凑布局降级使用。
- **定宽整数与硬件 IEEE-754 `f64`**：
  - 在词法/语法分析、`const` 求值、类型检查、MIR（`NumKind`、`NarrowInt`、`Cast`）、验证器位宽不变式以及 ARM64/x86-64 双后端全面新增 `u8`、`i32`、`u32`。
  - 新增硬件 IEEE-754 `f64` 类型、小数与科学计数法浮点字面量、算术/比较/取负/转换指令（`ConstF64`、`BinaryF64`、`UnaryF64`、x86-64 全范围 `u64 <-> f64` 转换及 NaN 感知的 `ucomisd`/`fcmp`），并新增 `print_f64`、`println_f64` 与 `assert_approx_f64(a, b, eps)` 内建函数。
  - 验证器对有符号转无符号（`i64`/`i32` -> `usize`/`u32`/`u8`）强制证明非负（`>= 0`），并对 `f64` 除法跳过整数除零检查。
- **堆容器与完整 POSIX 系统标准库（`src/stdlib.rs` 全部 11 个模块）**：
  - 新增 `HeapPtr<T>` 与 9 个 `unsafe` 内建函数：`heap_alloc::<T>`、`heap_realloc::<T>`、`heap_free::<T>`、`heap_read::<T>`、`heap_write::<T>`、`heap_null::<T>`、`heap_is_null::<T>`、`str_ptr`、`str_from_raw`，底层对应紧凑布局 `HeapElemKind`（`U8` 1B、`I32`/`U32` 4B、`Slots(n)` `n*8`B）。
  - `std::option`：新增泛型 `Option<T>`（`is_some`、`is_none`、`unwrap_or`）与 `Result<T, E>`（`is_ok`、`is_err`、`unwrap_or`），完整保留 `OptionI64` 与 `OptionUsize`。
  - `std::vec`：泛型动态数组 `Vec<T>`（`new`、`with_capacity`、`len`、`cap`、`is_empty`、`push`、`pop`、`at`、`set`、`clear`、`free`）。
  - `std::string`：可变 UTF-8 `String`（`new`、`with_capacity`、`from_raw_parts`、`from_str`、`len`、`is_empty`、`push_byte`、`push_str`、`push_i64`、`byte_at`、`as_str`、`eq_str`、`hash`、`clear`、`free`）。
  - `std::map`：开放寻址哈希表 `HashMapI64<V>`（双射 SplitMix64 哈希，正确处理 `i64::MIN`）与 `StrMap<V>`（持有 `String` 键，FNV-1a 哈希），支持墓碑槽复用与自动扩缩容重哈希。
  - `std::env`：`args_count`、`arg_at`、`get_var`（区分未设置与空字符串）；全部 4 个目标的 `emit_c_main` 均通过 `__rt_init_args` 转发 C `(argc, argv)`。
  - `std::io`：`eprint_str`、`eprintln_str`、`read_line`。
  - `std::fs`：`write_string`、`read_to_string`、`exists`、`remove_file`。
  - `std::net`：IPv4 TCP `TcpListener`（`bind`、`local_port`、`accept`、幂等 `close`）与 `TcpStream`（`connect`、`write_str`、`read_string`、幂等 `close`）。
- **`extern "C"` C FFI 互操作与透明审计**：
  - 支持 `extern "C" { ... }` 声明块、C ABI 类型校验（`CArgKind`、`CRetKind`）、`requires`/`ensures` 契约（含 `result`、`old(...)`），并强制调用点位于 `unsafe { ... }` 内。
  - 对称实现 AAPCS64（`x0..x7` / `d0..d7`）与 SysV AMD64（`%rdi..%r9` / `%xmm0..%xmm7`，`%eax = used_xmm`）C 调用约定，保证 16 字节栈对齐、支持栈溢出参数传递与返回值符号/零扩展（含 `_Bool`）。
  - 内嵌极简 C99 POSIX 运行时（`src/codegen/runtime_c.rs`，由 `clang -std=c99` 链接，兼容 `SO_NOSIGPIPE`/`MSG_NOSIGNAL`，OOM 时以退出码 `104` 终止）。
  - 在 `VerificationReport`、LSP Hover 与 JSON 验证证书（`src/cert.rs` 中的 `summary.ffi_calls_count` 及函数级 `ffi_calls`）中透明记录去重后的 FFI 调用列表。
- **作用域感知借用检查与悬垂引用拦截（`src/typeck.rs`）**：
  - 静态拒绝返回指向局部变量的引用或切片（覆盖 `return`、尾表达式、`let` 别名、`if`、`match` 与代码块），允许重借用或子切片返回输入引用参数。
  - 按词法作用域深度追踪 `let r = &x;` / `let r = &mut x;` 借用，拦截借用期内的冲突借用与赋值，并在作用域退出或重新绑定时释放。
- **示例与工具链**：
  - 新增综合展示示例 `examples/systems_demo.rt`（覆盖泛型、`f64`、定宽整数、`Vec<T>`、`String`、`HashMapI64<V>`、`StrMap<V>`、`extern "C"`、`std::fs` 与回环 `std::net`）。
  - 更新 `src/opt.rs` 以正确处理 `ConstF64`、`Cast`、`NarrowInt`、`Heap*` 以及带副作用的 `ExternCall`。
  - 更新 `src/lsp.rs`，新增 `Item::ExternBlock` 的 Hover/文档符号及 `FFI calls (extern "C")` 计数展示。

## [0.2.0] - 2026-12-19

### 新增
- **多文件模块系统与内嵌已验证标准库**：
  - 支持 `mod`、`use`（单符号、模块、通配 `*`、别名 `as`）、跨模块 `pub` 可见性校验与循环依赖检测（`src/module.rs`）。
  - 内嵌经编译器静态验证的标准库模块：`std::option`、`std::math`、`std::mem`、`std::slice`（`src/stdlib.rs`）。
- **语言核心能力大幅增强**：
  - 支持带数据载荷的代数枚举 `enum`、`impl Enum` 方法以及带**编译期穷尽性检查的 `match`** 表达式。
  - 支持 `const` 编译期常量，可直接用于 `[T; CONST]` 数组长度、代码与契约。
  - 支持自动验证的 `for var in start..end` 循环（自动注入范围不变式与 `#[total]` 终止度量，无需手写即可消除边界检查）。
  - 支持 `break`、`continue` 以及复合赋值运算符（`+=`, `-=`, `*=`, `/=`, `%=`, `&=`, `|=`, `^=`）。
  - 支持契约有界全称量词 **`forall(k in lo..hi => P)`**，求解器内建 Skolem 化与触发词实例化推理（`src/solver.rs`、`src/verifier.rs`）。
- **CFG 优化 Pass（`-O` / `--opt` / `--release`）**：
  - 实现基本块内常量折叠、代数化简、单槽位拷贝传播、死纯临时写入消除以及不可达基本块清理与压缩（`src/opt.rs`）。
- **完整配套开发者工具链**：
  - 支持 `rattle.toml` 项目发现与 `rattlec new <name>` 脚手架（`src/project.rs`）。
  - 内置原生测试框架 `rattlec test`，支持 `#[test]` 与 `runtime_assert` / `assert_eq_{i64,usize,bool}`（断言失败在 ARM64 与 x86-64 上统一以退出码 103 终止）。
  - 新增规范 AST 源码格式化器 `rattlec fmt [--check]`（`src/fmt.rs`）。
  - 新增零依赖标准 stdio JSON-RPC 语言服务器 `rattlec lsp`，提供实时验证诊断/反例、Hover 与文档符号大纲（`src/lsp.rs`）。
  - 新增 `--emit-cert <path.json>` 结构化 JSON 验证证书导出（`src/cert.rs`）。
- **示例与文档体系**：
  - 新增多文件综合验证示例工程 `examples/verified_pkg/` 与完整语言参考手册 `docs/LANGUAGE_GUIDE.md`。

## [0.1.0] - 2026-12-19

### 新增
- 初始版本：纯 Rust 编译器前端、类型与借用检查器、MIR/CFG 降级、内置 SMT 验证器、对称 ARM64 & x86-64 双架构后端（macOS & Linux）、示例程序、双语文档与端到端测试套件。
