# Rattle-ARM (`rattlec`)

[English README](README.md) | [语言与工具链手册](docs/LANGUAGE_GUIDE.md) | [架构设计](docs/ARCHITECTURE.md)

**Rattle-ARM** 是一个受 [anthropics/rattle](https://github.com/anthropics/rattle) 启发的独立开源、零第三方依赖、纯 Rust 实现的**形式化验证系统编程语言与完整开发者工具链**，原生支持 **ARM64 (AArch64)** 与 **x86-64**（覆盖 **macOS** 与 **Linux**）。

不同于原版 `anthropics/rattle`（仅支持无 glibc 的 x86-64 Linux，且需要 32 GiB 内存和 4～6 小时 5 阶段自举），**Rattle-ARM 在 Apple Silicon (macOS ARM64)、Linux ARM64 与 x86-64 上均可亚秒级编译、原生静态验证并生成可直接运行的真机二进制文件。**

---

## 核心特性（v0.2.0）

- **完整的现代系统语言语法（`.rt`）**：
  - `struct`、带数据载荷的 `enum` 与**编译期穷尽性检查 `match`**、`impl` 方法（`self` / `&self` / `&mut self`）、`const` 编译期常量（可直接用于 `[T; CONST]`）。
  - 定长数组 `[T; N]`、胖指针切片 `&[T]` / `&mut [T]`、已验证子切片 `&arr[lo..hi]`、复合赋值（`+=`, `-=` 等）、`break` / `continue`，以及**自动证明范围不变式与终止性的 `for i in lo..hi` 循环**。
  - **多文件模块系统**（`mod` / `use` / `pub` / `rattle.toml`）与**内嵌已验证标准库**（`std::option`、`std::math`、`std::mem`、`std::slice`）。
- **MIR 级静态形式化验证 + 全称量词**：
  - 支持 `requires`、`ensures`（含 `result` 与 `old(...)`）、`invariant`、`decreases`、`#[total]`、`assert`、有界全称量词 **`forall(k in lo..hi => P)`**，以及强制显式审计的 **`unsafe { assume { ... } }`**。
  - 内置线性整数与数组 SMT 求解器（带 GCD 整数紧缩的 Fourier-Motzkin 消元、Select-over-Store 数组读写公理、Skolem 化与触发实例化、精确欧几里得除法边界推理与可读反例定位）。
  - 编译期自动消除已证明的数组/切片边界检查与除零检查（`--unproved` 模式自动保留运行时保护以便快速原型迭代）。
- **优化器与对称原生双架构后端**：
  - `-O` / `--opt` / `--release` CFG 优化 Pass（常量折叠、代数化简、拷贝传播、死纯临时变量消除、不可达基本块清理）。
  - 完全对称支持 `aarch64-apple-darwin`、`aarch64-unknown-linux-gnu`、`x86_64-apple-darwin` 与 `x86_64-unknown-linux-gnu`。
- **完整配套开发者工具链**：
  - `rattlec new <name>` — 一键生成标准多文件项目骨架（`rattle.toml`、`src/` 与 `#[test]` 用例）
  - `rattlec test` — 内置原生测试框架，静态验证并真机执行全部 `#[test]` 函数
  - `rattlec fmt [--check]` — 规范 AST 代码格式化器
  - `rattlec lsp` — 标准 stdio JSON-RPC 语言服务器（实时推送形式化验证诊断与反例、Hover、符号大纲）
  - `--emit-cert <file.json>` — 导出结构化 JSON 验证证书，便于 CI 与 AI Agent 自动化审计

---

## 快速上手

```bash
cargo build --release

# 1. 在本机真机运行单文件验证示例
./target/release/rattlec run --verbose examples/vec_at.rt
./target/release/rattlec run --verbose examples/binary_search.rt

# 2. 在多文件工程中运行内置测试套件与主程序
(cd examples/verified_pkg && ../../target/release/rattlec test --verbose)
(cd examples/verified_pkg && ../../target/release/rattlec run --verbose)

# 3. 脚手架创建新项目
./target/release/rattlec new my_app

# 4. 导出 JSON 验证证书
./target/release/rattlec check examples/binary_search.rt --emit-cert cert.json

# 5. 格式化代码 / CI 校验格式
./target/release/rattlec fmt --check examples/verified_pkg/src/main.rt

# 6. 生成开启 -O 优化的 ARM64 / x86-64 汇编或目标文件
./target/release/rattlec emit-asm -O --target aarch64-unknown-linux-gnu examples/vec_at.rt
./target/release/rattlec build --obj -O --target x86_64-unknown-linux-gnu examples/binary_search.rt -o bsearch_x86.o

# 7. 运行全链路端到端测试套件
cargo test
```

---

## 开源协议

采用 [Apache License 2.0](LICENSE) 协议开源，致敬并受启发于 [anthropics/rattle](https://github.com/anthropics/rattle)。
