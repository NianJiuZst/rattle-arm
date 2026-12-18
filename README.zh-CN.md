# Rattle-ARM (`rattlec`)

[![CI](https://github.com/NianJiuZst/rattle-arm/actions/workflows/ci.yml/badge.svg)](https://github.com/NianJiuZst/rattle-arm/actions/workflows/ci.yml)
[![License: Apache-2.0](https://img.shields.io/badge/License-Apache--2.0-blue.svg)](LICENSE)

[English README](README.md) | [语言与工具链手册](docs/LANGUAGE_GUIDE.md) | [架构设计](docs/ARCHITECTURE.md)

**Rattle-ARM** 是一个受 [anthropics/rattle](https://github.com/anthropics/rattle) 启发的独立开源、零第三方依赖、纯 Rust 实现的**形式化验证系统编程语言与完整开发者工具链**，原生支持 **ARM64 (AArch64)** 与 **x86-64**（覆盖 **macOS** 与 **Linux**）。

不同于原版 `anthropics/rattle`（仅支持无 glibc 的 x86-64 Linux，且需要 32 GiB 内存和 4～6 小时 5 阶段自举），**Rattle-ARM 在 Apple Silicon (macOS ARM64)、Linux ARM64 与 x86-64 上均可亚秒级编译、原生静态验证并生成可直接运行的真机二进制文件。**

---

## 核心特性（v0.3.0）

- **泛型与单态化（`<T>`）**：
  - 支持泛型 `struct`、`enum`、`impl` 与 `fn`，支持 turbofish 语法（`Pair::<i64, f64>::new(...)`、`identity::<i64>(...)`），由按需驱动的 AST 单态化 Pass（`src/generics.rs`）展开为具体类型与符号。
  - 标准库新增泛型 `std::option::Option<T>` 与 `std::option::Result<T, E>`（完整保留 v0.2.0 的 `OptionI64` / `OptionUsize`），并支持自定义多参数泛型如 `Pair<A, B>`。
- **多整数位宽、字节字面量与硬件 IEEE-754 `f64`**：
  - 支持定宽整数 `u8`、`i32`、`u32`、`i64`、`usize`（验证器内建位宽范围不变式，后端精确执行截断与符号/零扩展），以及严格 `u8` 类型的字节字面量（`b'a'`、`b'\n'`、`b'\xNN'`）。
  - 支持硬件 IEEE-754 `f64` 字面量（含科学计数法）、四则运算、比较、显式 `as` 转换、`print_f64` / `println_f64` 与 `assert_approx_f64(a, b, eps)`。
- **堆容器与完整 POSIX 系统标准库（全部 13 个 `std::*` 模块）**：
  - 基于紧凑布局 `HeapPtr<T>` 实现的堆容器：`std::vec::Vec<T>`、`std::string::String` 以及开放寻址哈希表 `std::map::{HashMapI64<V>, StrMap<V>}`。
  - 跨 ARM64 与 x86-64（macOS & Linux）的完整 POSIX 系统库：`std::env`（命令行参数与环境变量）、`std::io`（`eprint_str`、`eprintln_str`、`read_line`）、`std::fs`（`write_string`、`read_to_string`、`exists`、`remove_file`）、IPv4 TCP `std::net`（`TcpListener`、`TcpStream`）、`std::process`（`exit`）与 `std::time`（`monotonic_ms`、`sleep_ms`）。
  - 完整保留并向后兼容 v0.2.0 的 `std::option`、`std::math`、`std::mem`、`std::slice`。
- **作用域感知借用检查与悬垂引用拦截**：
  - 静态拒绝返回指向局部变量的引用或切片（覆盖 `return`、尾表达式以及经由 `let` 别名、`if`、`match`、块透传的悬垂路径），同时允许对输入引用/切片参数进行重借用与子切片返回。
  - 按词法作用域深度追踪 `let r = &x;` / `let r = &mut x;` 借用，拒绝借用期间的冲突借用或修改，并在作用域结束或重新绑定时自动释放。
- **`extern "C"` C FFI 互操作与透明审计**：
  - 原生实现 AAPCS64（`x0..x7` / `d0..d7`）与 SysV AMD64（`%rdi..%r9` / `%xmm0..%xmm7`）C ABI 调用约定，保证 16 字节栈对齐并支持栈溢出参数传递。
  - 所有 `extern "C"` 调用强制置于 `unsafe { ... }` 中，支持声明 `requires` / `ensures` 契约，并在 `VerificationReport` 输出、LSP Hover 与 `--emit-cert` JSON 证书（`summary.ffi_calls_count` 及函数级 `ffi_calls`）中完整记录审计信息。
- **MIR 级静态形式化验证 + 全称量词**：
  - 支持 `requires`、`ensures`（含 `result` 与 `old(...)`）、`invariant`、`decreases`、`#[total]`、`assert`、有界全称量词 **`forall(k in lo..hi => P)`**、整数位宽约束、有符号转无符号非负证明，以及显式审计的 **`unsafe { assume { ... } }`**。
  - 编译期自动消除已证明的数组/切片边界检查与整数除零检查（`--unproved` 模式保留运行时保护以便快速原型迭代）。
- **优化器与对称原生双架构后端**：
  - `-O` / `--opt` / `--release` CFG 优化 Pass（常量折叠、代数化简、拷贝传播、死纯临时变量消除、不可达基本块清理，完整适配 `f64`、类型转换、堆操作与 `extern "C"` 副作用）。
  - 完全对称支持 `aarch64-apple-darwin`、`aarch64-unknown-linux-gnu`、`x86_64-apple-darwin` 与 `x86_64-unknown-linux-gnu`，链接内嵌极简 C99 POSIX 运行时（`src/codegen/runtime_c.rs`）。
- **完整配套开发者工具链**：
  - `rattlec new <name>` — 一键生成标准多文件项目骨架（`rattle.toml`、`src/` 与 `#[test]` 用例）
  - `rattlec test` — 内置原生测试框架，静态验证并真机执行全部 `#[test]` 函数
  - `rattlec fmt [--check]` — 规范 AST 代码格式化器
  - `rattlec lsp` — 标准 stdio JSON-RPC 语言服务器（实时推送形式化验证诊断与反例、含 FFI 调用数的 Hover、符号大纲）
  - `--emit-cert <file.json>` — 导出含 `ffi_calls` 审计字段的结构化 JSON 验证证书，便于 CI 与 AI Agent 自动化审计

---

## 快速示例

```rust
use std::option::{Option, Result};
use std::vec::Vec;

extern "C" {
    fn sqrt(x: f64) -> f64;
}

struct Pair<A, B> {
    first: A,
    second: B,
}

fn safe_ratio(num: f64, den: f64) -> Result<f64, i32> {
    if den == 0.0 {
        Result::<f64, i32>::Err(-1)
    } else {
        Result::<f64, i32>::Ok(num / den)
    }
}

fn main() {
    let p = Pair::<i64, f64> { first: 42, second: 9.0 };
    let root = unsafe { sqrt(p.second) }; // 在验证报告与 JSON 证书中显式审计为 FFI 调用
    assert_approx_f64(root, 3.0, 0.000001);
    println_f64(root);

    let mut items = Vec::<Option<i64>>::new();
    items.push(Option::<i64>::Some(p.first));
    assert_eq_usize(items.len(), 1);
    let first = items.at(0); // 静态证明 `requires { index < self.len }`
    println_i64(first.unwrap_or(-1));
    items.free();

    let r = safe_ratio(21.0, 4.0);
    assert_approx_f64(r.unwrap_or(0.0), 5.25, 0.000001);
}
```

完整 v0.3.0 综合示例（泛型、`f64`、定宽整数、`Vec<T>`、`String`、`HashMapI64<V>`、`StrMap<V>`、`extern "C"`、`std::fs` 与回环 `std::net`）请见 [examples/systems_demo.rt](examples/systems_demo.rt)；多文件包工程示例请见 [examples/verified_pkg/](examples/verified_pkg/)。

---

## 快速上手

### 前置要求
- Rust 工具链（`rustc` / `cargo`）
- 系统 `clang`（用于汇编并链接内嵌 C99 POSIX 运行时）

### 构建与运行
```bash
cargo build --release

# 1. 在本机真机运行单文件验证示例（含 v0.3.0 系统编程综合示例）
./target/release/rattlec run --verbose -O examples/systems_demo.rt
./target/release/rattlec run --verbose examples/vec_at.rt
./target/release/rattlec run --verbose examples/binary_search.rt
./target/release/rattlec run --verbose examples/stats_slice.rt
./target/release/rattlec run --verbose examples/fib_total.rt

# 2. 在多文件工程中运行内置测试套件与主程序
(cd examples/verified_pkg && ../../target/release/rattlec test --verbose)
(cd examples/verified_pkg && ../../target/release/rattlec run --verbose)

# 3. 脚手架创建新项目
./target/release/rattlec new my_app

# 4. 导出 JSON 验证证书（包含 FFI 调用审计信息）
./target/release/rattlec check examples/systems_demo.rt --emit-cert cert.json

# 5. 格式化代码 / CI 校验格式
./target/release/rattlec fmt --check examples/systems_demo.rt examples/verified_pkg/src/main.rt

# 6. 生成开启 -O 优化的 ARM64 / x86-64 汇编或目标文件
./target/release/rattlec emit-asm -O --target aarch64-unknown-linux-gnu examples/vec_at.rt
./target/release/rattlec build --obj -O --target x86_64-unknown-linux-gnu examples/binary_search.rt -o bsearch_x86.o

# 7. 启动 LSP 语言服务器（stdio JSON-RPC）
./target/release/rattlec lsp
```

### 运行完整端到端测试套件
```bash
cargo test
```

---

## 文档

- [语言与工具链手册](docs/LANGUAGE_GUIDE.md)
- [架构设计](docs/ARCHITECTURE.md)
- [变更日志（中文）](CHANGELOG.zh-CN.md) | [Changelog (EN)](CHANGELOG.md)

## 开源协议

采用 [Apache License 2.0](LICENSE) 协议开源，致敬并受启发于 [anthropics/rattle](https://github.com/anthropics/rattle)。
