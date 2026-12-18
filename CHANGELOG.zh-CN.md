# 变更日志

本文档记录 **Rattle-ARM (`rattlec`)** 的所有重要变更。

## [0.1.0] - 2026-12-19

### 新增
- **前端与类型系统**：实现词法分析器、递归下降/Pratt 解析器与类型检查器，支持 `i64`、`usize`、`bool`、`str`、`()`、结构体、`impl` 方法（`self`/`&self`/`&mut self`）、定长数组、`&[T]`/`&mut [T]` 切片、子切片 `&arr[lo..hi]`、`unsafe` 块以及函数调用可变借用别名冲突检查。
- **双层 MIR 与 CFG 降级**：结构化 MIR 用于精确 Hoare 逻辑验证，线性基本块 CFG 供全部后端统一消费（支持 `rattlec emit-mir` 导出检查）。
- **静态形式化验证器与内置 SMT 求解器**：
  - 支持 `requires`、`ensures`（含 `result` 与 `old(...)`）、`assert`、带显式审计的 `unsafe { assume }`、`invariant`、`decreases` 以及 `#[total]` 终止性验证。
  - 内置线性整数与数组求解器，支持 GCD 整数紧缩、等式消元、Select-over-Store 数组读写公理、精确欧几里得除法边界推理与反例生成。
  - 编译期自动消除已证明的数组/切片边界检查与除零检查。
- **原生 ARM64 与 x86-64 双架构后端**：
  - 对称支持 `aarch64-apple-darwin`、`aarch64-unknown-linux-gnu`、`x86_64-apple-darwin` 与 `x86_64-unknown-linux-gnu`。
  - 完整处理超大栈帧（> 4096 字节）、多槽位结构体 `sret` 返回、超寄存器数量的栈传参以及纯汇编内置 I/O 与 panic 运行时存根。
- **命令行工具、示例与 CI**：
  - 提供 `rattlec` 子命令：`check`、`build`、`run`、`emit-mir`、`emit-asm`、`targets`。
  - 附带正向验证示例（`vec_at.rt`、`binary_search.rt`、`stats_slice.rt`、`fib_total.rt`）与反例演示（`fail_bounds.rt`）。
  - 提供顶层全链路真机测试与 4 平台跨架构汇编校验（`tests/e2e.rs`），以及覆盖 macOS ARM64 与 Linux x86-64 的 GitHub Actions CI。
