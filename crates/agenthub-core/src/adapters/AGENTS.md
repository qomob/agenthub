# adapters/ — 适配器规则

> adapter 只回答「在哪、支持什么」；**绝不写**。写入只由 `ops.rs` / `mcp.rs` 执行。

- 两种形态：`builtin.rs`（手写 `AgentAdapter`）与 `declarative.rs`（声明式 catalog）。新增前先看 `docs/ADAPTER-SPEC.md` 的能力等级（L0–L4）与证据要求。
- 能力诚实：没有真机运行证据的能力标 `Unverified` / `VerificationRequired`，不允许「猜成 Supported」；`symlink_support` / `plugin_support` / `restart` 必须有文档或实测证据。
- 路径一律 `PathBuf` 拼接并返回绝对路径；不要假设固定目录结构；root 必须来自 adapter 声明或用户显式 custom root。
- 新增/改 adapter 同步：
  1. 在 `all_adapters()` 注册（`builtin.rs` / `declarative.rs`）；
  2. `docs/ADAPTER-SPEC.md` 矩阵 + `docs/AGENT-COMPATIBILITY.md` 路径证据；
  3. `crates/agenthub-core/tests/adapters_catalog.rs` 与 `adapters_extended.rs`；
  4. 若命令面变化，重生成 `docs/contract/COMMAND-CATALOG.md`。
- 不要把 adapter 特例泄漏进 `ops.rs` / `service.rs`；MCP 格式差异放 `mcp.rs` 的 codec（`SUPPORTED_FORMATS` + `read_entries` / `write_entries`）。
