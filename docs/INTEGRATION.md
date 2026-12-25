# 外部工具集成（Engine API v1）

AgentHub 的事务变更引擎不仅服务自己的 GUI/CLI，也可以被其他工具调用：技能管理器、Agent 管理器、IDE 插件、团队脚本或 Agent 自己。本文定义 **Engine API v1** 的稳定契约、调用方式、审批语义与安全边界。

> 状态基准：2026-12-25（0.6.0 之后）。契约元数据以 `agenthub engine info --json` 为准；新增字段属于兼容变更，破坏性变更会提升 `apiVersion`。

## 1. 三种接入形态

| 形态 | 面向 | 入口 | 稳定性 |
|---|---|---|---|
| **CLI JSON**（跨语言首选） | 任何语言的外部工具（含 Tauri/Electron/Go/Python） | `agenthub --json ...`，优先用随 `.app` 分发的 `agenthub-cli` sidecar | Engine API v1 稳定 |
| **Rust crate** | Rust / Tauri 工具直接嵌入 | 依赖 `agenthub-core`，使用 `AgentHub::engine_*` 与 `approve_operation_as` / `apply_operation_approved_as` | `engine_*` 方法 + `engine` 模块类型为 v1 façade；其余模块可能变动 |
| **MCP stdio** | Agent 在任务中调用 | `agenthub mcp serve`（6 个工具，只读为主） | 只读 / 仅生成待审批计划；**不提供 approve/apply** |

外部工具**不应**复刻计划生成、快照、CAS、回滚逻辑——那正是本引擎要提供的。也不要绕过本契约直接读写 `~/.agenthub` 数据库或 Agent 目录。

数据隔离：设置 `AGENTHUB_HOME`（或 `--home <DIR>`）与 `AGENTHUB_DATA_DIR` 可为每个工具/调用方使用独立数据目录。`engine info` 会回报当前 `home` / `dataDir` / `libraryRoot`，便于外部工具确认隔离是否生效。

## 2. 发现契约：`engine info`

```bash
agenthub --json engine info
```

成功时输出 `ApiResult` 信封，`data` 关键字段：

| 字段 | 含义 |
|---|---|
| `contract` | 固定 `"agenthub.engine"` |
| `apiVersion` | 本文档定义的契约版本，当前 `"1"` |
| `engineVersion` | 引擎二进制版本（semver） |
| `schemaVersion` | SQLite schema 版本（仅信息性；打开时自动迁移） |
| `home` / `dataDir` / `libraryRoot` | 当前生效路径，用于核对隔离 |
| `approvalTtlMinutes` | 审批 token 有效期（当前 15 分钟） |
| `trustedCallerRoles` / `deniedCallerRoles` | `["local","cli","gui"]` / `["mcp","remote"]` |
| `transports` | `["rust-crate","cli-json","mcp-stdio"]` |
| `operations` | 本版本可用的逻辑操作、CLI 命令、是否写状态、是否需审批 token |
| `adapters` | `{ total, l4Verified, verificationRequired }` 能力摘要（不夸大为全部已验证） |

调用方应先检查 `contract` / `apiVersion`，并按 `operations` 做能力发现，不要把命令面写死为唯一依据（在 v1 内 `operations` 只会追加）。

## 3. 统一信封与退出码

`engine` 命令与既有 v3.1 命令（`operations preview|approve|apply|recover`、`agents inspect`）在 `--json` 下统一使用 `ApiResult`：

```json
{ "ok": true, "data": { ... }, "requestId": "uuid" }
{ "ok": false, "error": { "code": "PLAN_STALE", "message": "...", "retryable": false }, "requestId": "uuid" }
```

- 成功信封写 **stdout**；失败信封写 **stderr**，且 stdout 为空。
- 一次调用一个 `requestId`；错误码来自 `agenthub-core::contract::ErrorCode`。
- 退出码与错误码类别一致：

| 退出码 | 含义 | 典型错误码 |
|---|---|---|
| `0` | 成功 | — |
| `2` | 部分成功 / partial | `PARTIAL_APPLY` |
| `3` | 无效输入 / 不支持的能力 | `INVALID_INPUT`、`INVALID_SKILL`、`UNSUPPORTED_CAPABILITY`、`UNVERIFIED_ADAPTER`、`PERMISSION_DENIED`、`PATH_ESCAPE`、`MCP_VERSION_MISMATCH` |
| `4` | 需要（重新）审批 / 计划过期 / token 错误 | `PLAN_STALE`、`RESOURCE_CONFLICT` |
| `5` | 运行时失败 / 需要人工恢复 | `EXTERNAL_MODIFICATION`、`ROLLBACK_BLOCKED`、`SECRET_LOCKED`、`EXECUTOR_UNAVAILABLE`、`INTERNAL` |

上下文重映射：`operations approve` / `operations apply` 中 `Blocked`（未审批、token 错误等）归类为 `PLAN_STALE`（退出码 4）；`operations apply` 的 CAS 竞态（`ExternalModification`）保持退出码 5。

> 旧命令（`skills import/install`、`mcp distribute` 等）仍有既有 legacy JSON 形状与退出码。外部工具请使用下面的 `engine` 命令 + `operations` 命令；legacy 命令不在 v1 稳定契约内。

## 4. 标准变更流程：Skill

外部工具的一句需求是「把这份 skill 安全地装到这些 Agent」。流程**不跳过** AgentHub 的审批链：

```bash
# 0) 发现契约（可选但推荐）
agenthub --json engine info

# 1) 请求：导入中央库 + 生成安装计划。只写库/DB，不写任何 Agent 目录。
agenthub --json engine request-skill \
  --path /path/to/skill-or-dir-or-zip-or-SKILL.md \
  --agents codex,workbuddy
# → data.imported { skill, version, created, warnings }
#   data.plan { operationId, planHash, items[], summary, warnings, approvalState: "none", ... }

# 2) 预览（把计划展示给人：目标路径、动作、hash、warning、是否需要重启）
agenthub --json operations preview <operation-id>

# 3) 人确认后批准：把批准绑定到精确的 planHash，返回一次性 token（只显示一次）
agenthub --json operations approve <operation-id> --plan-hash <planHash>
# → data { operationId, planHash, approvalToken, expiresAt, callerRole: "cli" }

# 4) 应用：带 token（+ 可选 idempotency key 以便安全重试）
agenthub --json operations apply <operation-id> \
  --token <approvalToken> --idempotency-key <your-key>
# → data 为 OperationResult 平铺字段 + planHash + idempotencyKey

# 5a) 成功后的撤销
agenthub --json engine rollback <operation-id>

# 5b) 失败/部分成功后的恢复（按持久 journal 续作或补偿）
agenthub --json operations recover <operation-id>
```

要点：

- `engine request-skill` 等价于导入 + 计划；若计划失败，已导入的版本仍留在中央库（内容寻址、幂等）。
- 计划只记录在 AgentHub DB；**未批准不写 Agent 目录**。`planHash` 只覆盖语义 payload；警告/展示字段变化不会使审批失配。
- `approvalToken` 只存 SHA-256（DB），明文仅在 approve 响应出现一次，TTL 15 分钟；apply 后不可重放。
- `apply` 前 preflight 逐项校验：目标必须在白名单根内、目标 hash 与计划一致（CAS）；任一失败整次零写入。目标在预览后被外部修改 → 拒绝覆盖。
- `engine rollback` 会拒绝覆盖回滚前被外部修改的目标；`rollback` 结果状态 `partial` / 失败按上表退出码返回。
- `source` 支持文件夹、`.zip`、`SKILL.md`、Git URL（`--git` + 可选 `--ref`）。只有显式 Git 导入会触发出站 `git clone`；其余全程本地、不联网。

### 4.1 MCP 分发流程

```bash
agenthub --json engine request-mcp --server <server-id-or-name> --agents codex,workbuddy
# 之后同样 operations preview → approve → apply → engine rollback
```

**v1 的已知边界**：`engine request-mcp` 只针对**已存在**的 MCP 定义生成分发计划。MCP 定义的创建与凭据设置目前没有 CLI 入口，需经 GUI 或 Rust crate 的 `mcp_upsert` + `mcp_set_secret`。CLI 不会把 env/header 值放入计划；Git/MCP 凭据值只存 macOS Keychain。

### 4.2 不带审批的快速路径（不推荐给外部工具）

`agenthub skills install --yes` / `mcp distribute --yes` 仍然存在，但它们自动签发票据（审计记为 `local-user(yes)`），不具备「展示给人 → 绑定 planHash → 显式批准」的完整语义。外部工具在 v1 应使用上面的 `engine request-*` → `operations approve` → `operations apply` 流程。

## 5. Rust 嵌入示例

```rust
use agenthub_core::engine::{EngineMcpRequest, EngineSkillRequest};
use agenthub_core::model::{CallerRole, ImportSource, InstallStrategy};
use agenthub_core::{AgentHub, CoreConfig};

let hub = AgentHub::open(CoreConfig::resolve()?)?;
let info = hub.engine_info()?;               // 先核对 contract / apiVersion
assert_eq!(info.contract, "agenthub.engine");

let request = hub.engine_request_skill(EngineSkillRequest {
    source: ImportSource::Folder { path: "/path/to/skill".into() },
    skill_path: None,
    version_label: None,
    notes: None,
    agents: vec!["codex".into(), "workbuddy".into()],
    strategy: Some(InstallStrategy::Copy),
    force: false,
})?;
let plan = &request.plan;                    // 展示给人：plan.items / plan_hash / warnings

let grant = hub.approve_operation_as(CallerRole::Local, &plan.operation_id, &plan.plan_hash)?;
let result = hub.apply_operation_approved_as(
    CallerRole::Local,
    &plan.operation_id,
    &grant.approval_token,
    Some("external-tool-1"),
)?;
```

- 嵌入方**必须**在调用 `approve_operation_as` 前把计划展示给用户；`CallerRole` 是审计归属标签，不是密码学身份，宿主工具对用户授权负责。
- 嵌入方直接调用 core 时使用 `CallerRole::Local`（审计标签 `local-user`）；经 CLI 调用时 CLI 固定传 `Cli`（`local-user(cli)`）；不要传 `Mcp`/`Remote`（会在任何锁/磁盘访问前被拒绝）。
- 嵌入方与 GUI/CLI 共用同一个数据目录时，引擎自带的 runtime lock / 库锁 / SQLite WAL 会串行化写入；锁忙时返回 `Blocked`（可重试）。

## 6. MCP 端点（Agent 调用）

`agenthub mcp serve` 提供 6 个工具：`agenthub_agents`、`agenthub_capabilities`、`agenthub_health`、`agenthub_handoff_read`、`agenthub_handoff_write`、`agenthub_request_change`。

- 只读工具 + `agenthub_request_change`（仅 `install_skill` / `distribute_mcp` 的**计划**，返回 `operationId` + `planHash`，不 approve/apply）。
- 工具调用不持有审批能力；`Mcp`/`Remote` 角色被引擎默认拒绝。人仍在 GUI/CLI 完成批准。
- 需要完整能力发现时，Agent 可先调用 `agenthub_capabilities` / `agenthub_health`；协议版本只声明 `2025-06-18`，未知版本降级到基线。

## 7. 安全边界与明确不保证

**保证（代码强制，有回归测试）**：计划与审批 hash 绑定、一次性 token + TTL、目标白名单、外部修改 CAS 拒绝、快照/补偿/journal 恢复、跨进程锁、非本地角色拒绝、凭据不入计划/审计。

**不保证 / 边界**：

- 应用不是沙箱，以当前用户权限运行；不防同用户恶意进程绕过 AgentHub 直接读写文件或 Keychain。
- `CallerRole` 是调用入口传入的标签，不是密码学身份；无法抵御完全控制的同用户进程伪造。
- 快照/备份会复制目标配置文件（可能含明文 token）且当前不加密；外部工具调用前应知晓这一已有风险。
- `engine.info` 的 `adapters` 只是摘要；`l4Verified` 之外的适配器仍为 `VerificationRequired` / 最高 L3，写操作前请按需在 UI 提示用户。
- 除显式 Git 导入外引擎不发起网络请求；不做遥测；`mcp` 配置中的 env/header 明文写入目标文件是 Agent 协议所需。

## 8. 版本与兼容策略

- **v1 内保证**：信封结构、错误码/退出码分类、`operations preview → approve → apply` 审批语义、`engine` 模块类型与服务方法的字段名（新增字段允许；删除/改名/改语义须升 `apiVersion`）。
- **可能变动且不在稳定契约内**：未列入 `engine info.operations` 的 CLI 命令、legacy JSON 形状、`agenthub-core` 非 `engine_*`/非 `contract` 模块、内部 DB schema（由自动迁移吸收）。
- 外部工具应检测 `contract` 与 `apiVersion`，收到 `UNSUPPORTED_CAPABILITY` 时降级或提示升级。

## 9. 回归证据

| 测试 | 覆盖 |
|---|---|
| `crates/agenthub-core/tests/engine_api.rs`（4） | `engine_info` 契约、request-skill → 审批 → apply → rollback（`last`）、未知 agent/server 的 `InvalidInput`、MCP 分发计划 |
| `crates/agenthub-cli/tests/engine_api.rs`（4） | 仅通过 CLI `--json` 信封完成全流程、错误只写 stderr + 分类退出码、`request-skill`/`request-mcp` 不写 Agent 目录、MCP 计划 |
| `crates/agenthub-core/tests/surface_contract.rs` | `engine` 4 个 CLI 命令纳入 `docs/contract/COMMAND-CATALOG.md`，命令面与源码 1:1 |
