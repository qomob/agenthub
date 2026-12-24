# crates/agenthub-core/src — 引擎规则

> 上层约定见根 [AGENTS.md](../../../AGENTS.md)。这里只写「改核心引擎时最容易破坏的契约」。

## 写入只有一条路

- 对真实 Agent 目录/配置的任何写入只能经 `ops.rs` 的 `Executor`（`preflight → snapshot → apply → verify → record`，失败逆序补偿）。`adapters/` 只描述「在哪、支持什么」；`mcp.rs` 的配置写回是受控例外（按条目 hash 校验 + 原子写 + 回读校验）。
- 计划必须先 `persist_plan`（`plan_hash` = 语义 payload 的 canonical SHA-256）。改 `PlanItem` 的语义字段时同步检查 `ops::plan_digest`，否则既有审批/回滚会失配。
- 修改类入口必须持有 `runtime.rs` 的 runtime lock；只读路径禁止加锁（回归见 `tests/runtime_lock.rs`）。

## 审批面（CallerRole）

- 入口默认收窄：`CallerRole::{Local, Cli, Gui, Mcp, Remote}`；只有本地可信面（Local/Cli/Gui）可调用 `approve_operation_as` / `apply_operation_approved_as`。Mcp/Remote 在任何读写前返回 `Error::Blocked`（→ `PERMISSION_DENIED`）。
- CLI 传 `CallerRole::Cli`，Tauri 命令层传 `CallerRole::Gui`；`approve_operation` / `apply_operation_approved` 等价于 `Local`（兼容入口）。不要新增绕过角色的 approve/apply 旁路。
- 审批 token 只存 SHA-256（`operations.approval_token_hash`），明文只在 `ApprovalGrant` 返回一次；不得写日志/审计/DB。
- `audit_events` 与 `logs/operations.log` 只写 id/kind/status/hash/actor，不写 secret、body 正文。

## 边界

- core 不依赖 Tauri、不引入 HTTP 客户端（`tests/surface_contract.rs` 守卫）；网络只允许用户显式触发的本机 `git clone`（`skill.rs`）。
- 新错误优先复用 `error.rs` 变体；对外 JSON 走 `contract.rs` 的 `ApiResult<T>`；枚举串用 snake_case（见 `model.rs` 顶部约定）。
- 验证层（`audit.rs` / `deps.rs` / `impact.rs` / `validation.rs` / `agent_health.rs`）只读、确定性、不联网、不执行 skill 脚本（白名单 `--version` 探测除外）。

## 改完先跑

```bash
./scripts/cargo.sh test -p agenthub-core
# 改了公开命令面 / 审批面时还要：
./scripts/cargo.sh test -p agenthub-core --test surface_contract
```
