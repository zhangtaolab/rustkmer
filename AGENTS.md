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
- **macOS 真机预检（Mac Studio，推送前执行，不等 GitHub CI 报错）**：局域网内可免密 SSH 直连 `macstudio`（`forrest@192.168.130.19`，Apple Silicon `arm64` macOS）。其 GitHub 仓库位于 `/Users/forrest/GitHub/rustkmer`（SSH remote 可直接 `git fetch origin`）。推送涉及代码/测试改动的里程碑前，必须在 Mac Studio 上预跑与 CI `1.101.0` 对齐的 fmt、clippy `-D warnings` 和相关 `cargo +1.101.0 test --locked`（或全量 `cargo test`）；涉及 pyo3 改动也同步验证 pyo3 clippy。注意：
  - Mac Studio 上的 `1.101.0` 工具链（含 clippy/rustfmt）安装在独立前缀 `/Users/forrest/.local/rust-1.101.0/bin`（不走 rustup 代理；调用时前置 `export PATH="$HOME/.local/rust-1.101.0/bin:$PATH"` 即可让 `cargo`/`rustc`/`clippy`/`rustfmt` 全部使用 `1.101.0`）。该机直连 `static.rust-lang.org` 下载大 tarball 极慢、清华镜像暂未同步 `1.101.0`（发布于 2026-12-24）、rsproxy 偶发 504；如需升级可用本机高速下载 bundle 后 `scp` 到 Mac Studio 执行 `install.sh --prefix=...`。
  - 严禁改动 `/Users/forrest/GitHub/rustkmer` 当前 checkout、未提交文件或 `.planning/`；统一用 `git -C /Users/forrest/GitHub/rustkmer worktree add /Users/forrest/GitHub/rustkmer-macos-ci/<branch> <commit-or-branch>` 创建平级隔离 worktree 编译测试（target 目录独立），测完执行 `git -C /Users/forrest/GitHub/rustkmer worktree remove --force ...` 清理。
  - 运行全量测试建议加 `cargo test --offline --locked --no-fail-fast`（`--no-fail-fast` 在 `--` 之前，避免首个失败套件提前中止后续测试目标掩盖其他 macOS 问题）。已知基线项：`tests/thread_pool_size_tests.rs` 的 `pool_size_matches_requested_threads` 在 **debug** `cargo test` 下于 macOS（无论 GitHub VM 还是真实 Mac Studio）稳定报 `requested=4 observed=13`（release 单跑则常为 9）：原因是 `normalize_dense_tables` 与 `sorted_write` 临时创建额外本地 rayon 池，而 macOS `sample <pid> 1`（`.planning/research/profiling/verify_threads.py`）统计 1 秒窗口内所有去重线程 ID 并取窗口最大值，跨阶段短暂线程被算进同一窗口；不修改 `.planning/` 或该测试，核对其余套件全绿即可。真机预检能可靠抓住 GitHub macOS 镜像掩盖的默认 `ulimit -n = 256` 等真实用户环境问题（如本次 compact 溢出句柄 EMFILE）。
<!-- MANUAL ADDITIONS END -->
