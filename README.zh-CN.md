# Rattle-ARM (`rattlec`)

[English README](README.md)

**Rattle-ARM** 是一个受 [anthropics/rattle](https://github.com/anthropics/rattle) 启发的独立开源系统级编程语言与静态契约验证编译器，采用零第三方依赖的纯 Rust 实现，原生支持 **ARM64 (AArch64)** 与 **x86-64** 双架构（覆盖 **macOS** 与 **Linux**）。

原版 `anthropics/rattle` 仅支持无 glibc 的 x86-64 Linux，且需要 32 GiB 内存和 4～6 小时 5 阶段自举；**Rattle-ARM 直接在 Apple Silicon (macOS ARM64)、Linux ARM64 与 x86-64 上秒级编译、原生验证并生成可直接运行的真机二进制文件。**

---

## 核心特性

- **类 Rust 表面语法（`.rt`）**：支持 `struct`、`impl` 方法（`&self` / `&mut self`）、定长数组 `[T; N]`、胖指针切片 `&[T]` / `&mut [T]`、子切片 `&arr[lo..hi]`、显式 `unsafe` 块以及基础可变借用别名冲突检查。
- **MIR 级静态形式化验证**：
  - 函数契约：`requires { ... }`、`ensures { ... }`（支持 `result` 与 `old(...)`）、`decreases { ... }`。
  - 全函数（`#[total]`）：要求通过循环与递归 `decreases` 证明必然终止，并在编译期消除越界与除零风险。
  - **Hoare 逻辑归纳验证**：对 `while` 循环采用标准前置/归纳步验证（`invariant` + `decreases`），而非不完备的循环展开。
  - **内置轻量 SMT 求解器**：基于线性整数算术 Fourier-Motzkin 消元（带 GCD 整数紧缩）、等式传播、McCarthy 数组读写公理（Select-over-Store）、精确欧几里得除法上下界公理，并能在验证失败时生成可读反例与精准源码定位。
  - **可信假设显式审计**：`assume { ... }` 仅允许写在 `unsafe { ... }` 内，并会在验证报告中强制列出所有依赖的可信假设。
- **零开销已验证索引**：编译期已证明安全的所有数组/切片访问与除法，后端直接消除运行时检查（在 ARM64 与 x86-64 汇编中标注 `[VERIFIED] bounds check eliminated`）；同时支持 `--unproved` 快速原型模式（自动插入运行时越界与除零保护）。
- **对称同构的 ARM64 & x86-64 原生后端**：
  - `aarch64-apple-darwin`（Apple Silicon macOS，Mach-O）
  - `aarch64-unknown-linux-gnu`（Linux ARM64，ELF）
  - `x86_64-apple-darwin`（Intel macOS，Mach-O）
  - `x86_64-unknown-linux-gnu`（Linux x86-64，ELF）

---

## 快速示例

```rust
struct SliceView {
    data: &[i64],
}

impl SliceView {
    #[total]
    fn at(&self, index: usize) -> i64
        requires { index < len(self.data) }
        ensures { result == self.data[index] }
    {
        self.data[index] // 编译期已证明不越界，生成的 ARM64/x86-64 代码零运行时边界检查
    }
}
```

更多复杂示例可查看 [examples/binary_search.rt](examples/binary_search.rt)（静态证明二分查找 `mid = lo + (hi - lo) / 2` 无越界、无除零且在 `#[total]` 下必然终止）与 [examples/stats_slice.rt](examples/stats_slice.rt)（可变切片、子切片与多字段结构体返回）。

---

## 快速上手

### 环境要求
- Rust 工具链（`rustc` / `cargo`）
- 系统 `clang`（用于将生成的原生汇编组装和链接为本地可执行文件或目标文件）

### 编译与运行
```bash
cargo build --release

# 在本机（如 Apple Silicon ARM64 或 Linux x86-64）验证并直接原生执行
./target/release/rattlec run --verbose examples/vec_at.rt
./target/release/rattlec run --verbose examples/binary_search.rt
./target/release/rattlec run --verbose examples/stats_slice.rt
./target/release/rattlec run --verbose examples/fib_total.rt

# 查看验证器拦截越界 Bug 并输出反例
./target/release/rattlec check examples/fail_bounds.rt

# 使用 --unproved 模式运行，触发运行时安全越界 panic（退出码 101）
./target/release/rattlec run --unproved examples/fail_bounds.rt

# 导出 MIR 或指定目标平台的原生汇编
./target/release/rattlec emit-mir examples/binary_search.rt
./target/release/rattlec emit-asm --target aarch64-apple-darwin examples/vec_at.rt
./target/release/rattlec emit-asm --target x86_64-unknown-linux-gnu examples/vec_at.rt

# 跨平台汇编生成目标文件
./target/release/rattlec build --obj --target aarch64-unknown-linux-gnu examples/binary_search.rt -o bsearch_arm64.o
```

### 运行全链路端到端测试
```bash
cargo test
```

---

## 与原版 `anthropics/rattle` 对比

| 维度 | `anthropics/rattle` | `rattle-arm` (`rattlec`) |
|---|---|---|
| 支持架构与系统 | 仅限 x86-64 Linux（无 glibc） | **ARM64 (AArch64) & x86-64**（macOS & Linux） |
| 编译器构建成本 | 基于 AnTT 的 5 阶段自举（4～6 小时，32 GiB 内存） | 纯 Rust 零外部 crate 依赖（**< 1 秒**） |
| 验证层级 | 端到端 MIR → 已验证 O3 x86 后端 → x86 处理器模型 | **MIR 层静态 Hoare 逻辑 + SMT 验证**（契约、越界、除零、终止性） |
| 代码生成后端 | 自举已验证 x86-64 后端 | 简洁对称的原生 ARM64 & x86-64 汇编后端 |
| 维护定位 | 官方不再维护的研究预览 | 可直接在本机编译、运行与扩展的开源实现 |

---

## 架构文档

完整编译管线、MIR/CFG 表示、SMT 求解策略以及 ARM64 / x86-64 ABI 细节详见 [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md)。

## 开源协议

采用 [Apache License 2.0](LICENSE) 开源协议，设计灵感来自 [anthropics/rattle](https://github.com/anthropics/rattle)。
