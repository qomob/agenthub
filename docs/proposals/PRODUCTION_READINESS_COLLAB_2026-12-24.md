# 生产就绪度审计 — Phase 2–3 执行报告（协作底座，2026-12-24）

> 审计对象：`HEAD 84c23a5` + 未提交工作树（L1–L3 协作底座及 40 适配器/验证修复）。
> 方法：独立只读审计 + 隔离环境（临时 `AGENTHUB_HOME`、临时项目、临时 SQLite）下的并发、输入边界、锁竞争与故障注入测试。未触碰真实 `~/.agenthub` 与真实 Agent 目录。
> 结论：**NO-GO（公开生产发布）**；协作底座核心通过功能/并发/边界测试，但发布级阻塞项仍在（见 §4）。

## 1. 执行测试与结果

### 1.1 并发 / 负载（隔离环境，真实 CLI 子进程 `mcp serve`）

每个会话执行：`initialize` → `agenthub_agents` → `agenthub_capabilities` → `agenthub_handoff_write`。

| 并发会话数 | 修复前 | 修复后 | 修复后 wall / P50 / P95 |
|---:|---|---|---|
| 1 | 1/1 | 1/1 | 0.04s / 33ms / 33ms |
| 10 | **1/10**（handoff_write 全部 `blocked: runtime is busy`） | **10/10** | 0.26s / 158ms / 249ms |
| 50 | **10/50** | **50/50** | 0.75s / 327ms / 666ms |

修复：MCP → 核心 `handoff_write` 会短暂持有跨进程 runtime lock，`collab.rs::call_tool` 现在对 `Error::Blocked` 最多重试 25 次 × 40ms（核心 `runtime::acquire` 仍保持立即 Blocked、不排队契约）；`collab_audit_tool` 增加 10×20ms 锁重试。`scripts/collab_verify.sh` 固定 6 路并行 MCP handoff 写入断言。

### 1.2 输入边界

| 测试 | 修复前 | 修复后 |
|---|---|---|
| MCP `agenthub_handoff_write` goal = 5 MiB | 成功，生成 5,243,242 字节 handoff JSON | 消息 > 1 MiB 时返回 JSON-RPC `-32600`，流继续（后续 `ping` 正常响应） |
| handoff 字段边界 | 无限制 | goal ≤ 4096 字符；单条列表项 ≤ 2048；每类列表 ≤ 200；agent 名 ≤ 128；序列化总量 ≤ 256 KiB；超限拒绝且不落盘 |
| 单测 | — | `handoff_limits_reject_oversized_fields`、`mcp_oversized_message_is_rejected_and_stream_continues` |

### 1.3 锁竞争与审计

| 测试 | 结果 |
|---|---|
| 外部持有 runtime.lock 时调用只读 MCP 工具（修复前） | 工具成功返回；`collab.tool.call` 审计记录数 40 → 40（**跳过，0 条**） |
| 持锁 80ms 后调用只读工具（修复后） | 工具成功；审计在锁释放后经重试记录（`mcp_audit_retries_under_short_lock_contention` PASS） |
| 持锁 150ms 后调用 `agenthub_handoff_write`（修复后） | 重试后成功，审计记录（`mcp_retries_when_runtime_lock_is_briefly_held` PASS） |
| **残余风险** | 另一进程长时间持锁（>200ms 审计重试窗口）时，读工具仍成功但该次审计可能缺失（best-effort）；已写入 `docs/COLLAB.md` |

### 1.4 协议健壮性

| 测试 | 修复前 | 修复后 |
|---|---|---|
| 畸形 JSON 行 | 返回 `-32700`（正常） | 同左（正常） |
| `protocolVersion: "2099-99-99"` | 原样回显未知版本 | 协商返回 `2025-06-18`（仅声明支持的版本）；合法 `2025-06-18` 原样回显 |
| 未知方法 / 未知工具 / 非法 kind | `-32601` / tool `isError` | 同左（测试覆盖） |

### 1.5 数据一致性与故障注入

| 测试 | 结果 |
|---|---|
| handoff Markdown 写入失败（目标路径为目录） | 修复前：JSON 已被更新为新 goal，MD 未更新（不一致）；修复后：`write_handoff_files` 回滚 JSON 至旧内容，两份保持一致（`handoff_write_rolls_back_json_when_markdown_write_fails` PASS） |
| `util::atomic_write` 目标为目录 | 修复前：目录被重命名为 `.agenthub-bak-*` 并遗留孤儿目录；修复后：拒绝覆盖目录（`atomic_write_refuses_to_overwrite_a_directory` PASS） |
| SCHEMA_V4 → V5 迁移 / 备份 / 失败回滚 | 已有 `stack_migration` / `validator` 测试全部通过（v5 新列、v4→v5 备份、失败保持 v3） |
| 硬崩溃在两次 rename 之间 | **未注入测试**；设计上 JSON 为权威、MD 为派生视图（写失败回滚已覆盖，硬崩溃窗口残留过期 MD） |
| DSH 等真实 Agent 写入 / 真实 MCP 客户端 | **NOT TESTED**（未授权、需隔离 profile / 登录态） |

### 1.6 自注册能力（P0-5 修复）

- 新增 `agenthub collab register-mcp --agents codex,zcode [--dry-run] [--yes]`：
  - 无定义且未带 `--yes` / `--dry-run`：退出码 2、不写 DB、不写 Agent 配置
  - `--yes`：创建/更新 MCP 定义（command = 当前 CLI 绝对路径，args = `["mcp","serve"]`）→ `mcp_plan_distribute` → apply 写入目标配置
  - 重复执行幂等（noop=1）
- 隔离实测：`.codex/config.toml` 生成 `[mcp_servers.agenthub]`，command 为 `<repo>/target/debug/agenthub`，args `["mcp","serve"]`
- 测试：`collab_cli.rs::collab_register_mcp_defines_and_distributes_the_endpoint`、`collab_verify.sh`

## 2. 回归测试结果（本轮执行）

| 套件 | 结果 |
|---|---|
| `cargo test -p agenthub-core` | **205 passed / 0 failed**（`tests/collab.rs` 15 项） |
| `cargo test -p agenthub-cli` | **41 passed / 0 failed**（`collab_cli.rs` 5 项） |
| `pnpm test` | 100 passed / 16 files |
| `pnpm build` | 通过 |
| `cargo check -p agenthub --lib` | 通过 |
| `scripts/collab_verify.sh` | **15 项 PASS** |

## 3. 已修复问题（本轮）

| 编号 | 问题 | 状态 |
|---|---|---|
| P0-5 | AgentHub 自身 MCP 端点无注册入口 | ✅ 新增 `collab register-mcp`，隔离验证通过 |
| P1-1 | handoff 双文件写失败留下半更新 | ✅ 非崩溃失败回滚 JSON；硬崩溃窗口残留（记录） |
| P1-2 | MCP/handoff 输入无上限 | ✅ 1 MiB 消息上限 + handoff 字段/总量上限，测试锁定 |
| P1-3 | 锁竞争时审计静默丢失 | 🟡 短时竞争经重试恢复；长时持锁仍可能缺失（记录残余） |
| P1-4 | 多进程并发 MCP 未测且失败 | ✅ 修复重试；1/10/50 并发与 6 路脚本断言通过 |
| P1-6 | 协议版本无校验 | ✅ 仅支持 `2025-06-18`，未知版本协商降级 |
| P2 | `atomic_write` 覆盖目录留下孤儿备份 | ✅ 拒绝覆盖目录 |

## 4. 仍未解决的发布阻塞项（NO-GO 原因）

| 编号 | 阻塞项 | 证据 |
|---|---|---|
| P0-1 | 工作树未提交（38+ 文件变更）、版本仍 0.5.0、无 release bundle | `git status`、`tauri.conf.json` v0.5.0 |
| P0-2 | 未签名 / 未公证（无 Apple Developer ID 凭据） | `tauri.conf.json` 无签名配置、`docs/SECURITY.md` R15 |
| P0-3 | **CLI 未打包进 `.app`**：`tauri.conf.json` 无 `externalBin`；GUI 安装包不含 `agenthub` 二进制，`mcp serve` / `handoff` / `bootstrap` 对普通桌面用户不可达 | grep 无 externalBin；CLI 为独立 crate |
| P0-4 | 真实 Agent（Codex/DSH/ZCode）作为 MCP 客户端尚未端到端验证（仅真实 stdio 子进程 + 协议级客户端） | 本报告 §1.5 |
| P1-5 | GUI 未接入 handoff/协作页面（仅 Tauri 命令 + TS API） | `src/pages` 无 handoff 引用 |
| P2 | `docs/SECURITY.md` 部分风险条目过时；无 CI workflow；`cargo audit` / `pnpm audit` 未执行；长时持锁审计缺失 | 静态检查 |

## 5. 最终判定

- **NO-GO（公开生产发布）**：存在未解决的 P0（脏工作树/无发布产物、未签名、CLI 未随 app 分发、真实 Agent MCP 客户端未验证）。
- 协作底座本身（L1–L3）在隔离环境的功能、并发、输入边界、锁重试、协议协商、数据回滚测试通过；在完成发布级阻塞项后可重新评估为 CONDITIONAL GO / GO。

## 6. 需要产品/负责人决策的事项

1. **CLI 分发方案**：把 `agenthub` 作为 Tauri sidecar 打包进 `.app`（需配置 `externalBin` + 构建脚本 + app 内定位路径），或提供独立安装器/Homebrew 分发。
2. **签名/公证**：Apple Developer ID 证书与 notary 凭据。
3. **版本与提交**：确认提交当前工作树并 bump 版本（建议 0.6.0）。
4. **真实 Agent 测试授权**：允许在隔离 profile（如临时 `DSH_HOME`）中用真实 DSH/Codex 作为 MCP 客户端连接 `agenthub mcp serve`。
5. **GUI**：是否本轮补 handoff 页面/时间线。
