# rustkmer Development Guidelines

Auto-generated from all feature plans. Last updated: 2025-12-20

## Active Technologies

- Rust 1.82+ stable channel + Python 3.11+ via PyO3 0.27.2 (013-pyo3-fuzzy-query)

## Project Structure

```text
src/
tests/
```

## Commands

cd src [ONLY COMMANDS FOR ACTIVE TECHNOLOGIES][ONLY COMMANDS FOR ACTIVE TECHNOLOGIES] pytest [ONLY COMMANDS FOR ACTIVE TECHNOLOGIES][ONLY COMMANDS FOR ACTIVE TECHNOLOGIES] ruff check .

## Code Style

Rust 1.82+ stable channel + Python 3.11+ via PyO3 0.27.2: Follow standard conventions

## Recent Changes

- 013-pyo3-fuzzy-query: Added Rust 1.82+ stable channel + Python 3.11+ via PyO3 0.27.2

<!-- MANUAL ADDITIONS START -->
## 开发节奏（用户明确要求，优先执行）

- **本地测试优先**：开发过程中所有构建、单测、集成测试、clippy/fmt/zero-C 静态检查、功能与真值验证脚本都必须在**本地优先跑通**（`cargo test --offline`、`python3 -m unittest`、本地真值/性能验证脚本等）。
- **不过度依赖 GitHub CI 做迭代调试**：严禁在本地尚未测完时通过反复 `git push` / 开 PR 触发 GitHub CI 来找错试错；CI 不作为逐步试错工具。
- **GitHub CI 只在本地开发达到阶段性里程碑时才使用**：即本地实现完整、相关本地测试与门禁已全部通过后，再推送分支并触发一次里程碑级 CI 验证/合并；合并前若需小修，仍先在本地修完测完再决定是否推送。
- **本机与 CI 工具链/架构对齐**：本机是 `aarch64` 而 GitHub `ubuntu-latest`/`windows-latest` 是 `x86_64`，且 CI `dtolnay/rust-toolchain@stable` 版本可能高于本机默认 toolchain；里程碑推送前核对 CI clippy 工具链版本（如 `cargo +1.101.0 clippy`），并额外对 `--target x86_64-unknown-linux-gnu` 跑 `clippy --all-targets -- -D warnings`，确保 `#[cfg(target_arch = "x86_64")]` 分支也在本地 lint 通过。
- **四平台交叉 clippy 预检（防止非 Linux `cfg` 编译错漏进 CI）**：macOS 无 `libc::posix_fadvise`，Windows 无 `/proc` 与 Linux `libc` 接口；仅跑本机与 Linux `x86_64` target 抓不到非 Linux 编译错。里程碑推送前除 Linux 双 target 外，还须本地跑通 `x86_64-pc-windows-msvc` 与 `x86_64-apple-darwin` 的 `cargo +1.101.0 clippy --offline --locked --target <target> --all-targets -- -D warnings`（`clippy`/`check` 只生成元数据不链接目标平台可执行文件，本机可直接跑）。本机缺这两个 target 的 std 时可用清华镜像安装：`RUSTUP_DIST_SERVER=https://mirrors.tuna.tsinghua.edu.cn/rustup rustup target add --toolchain 1.101.0 x86_64-pc-windows-msvc x86_64-apple-darwin`（官方源与 rsproxy 带日期路径在本机偶发 504/超时，清华镜像实测可用）。测试文件里仅在 Linux cgroup 测试中使用的导入/符号也必须加 `#[cfg(target_os = "linux")]`，避免 Windows/macOS 上 unused-import 触发 `-D warnings`。
<!-- MANUAL ADDITIONS END -->
