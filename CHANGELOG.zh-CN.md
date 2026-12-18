# 变更日志

本文档记录 **Rattle-ARM (`rattlec`)** 的所有重要变更。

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
