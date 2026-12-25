# AgentHub CLI

`agenthub` CLI 与桌面 GUI 共用同一个 `agenthub-core` 引擎，行为一致。安装 DMG 的用户可直接使用随应用分发的 `/Applications/AgentHub.app/Contents/MacOS/agenthub-cli`（无需 Rust 工具链）；从源码构建：`./scripts/cargo.sh build -p agenthub-cli`（产物 `target/debug/agenthub`），或 `pnpm sidecar` 生成 Tauri sidecar。

CLI 是同一引擎的薄前端，**默认只打印计划，不会写 Agent 目录**。全局参数：`--home <DIR>`（等价 `AGENTHUB_HOME`，用于隔离测试）、`--json`。

退出码：`0` 成功；`1` 旧（legacy）命令的通用失败；`2` 部分成功 / 计划包含 blocked/conflict / 缺少 `--yes`；`3` 无效输入 / 不支持的 v3.1 能力；`4` 需要审批 / 计划过期 / 审批过期或 token 错误；`5` 运行时失败 / 需要人工恢复。v3.1 命令（`operations preview|approve|apply|recover`、`agents inspect`）与外部引擎命令（`engine info|request-skill|request-mcp|rollback`）在 `--json` 下使用共享 `ApiResult` 信封（成功写 stdout，失败写 stderr）。

`--json` 输出中的 `applied` 字段仅在操作 `status=success` 时为 `true`；partial/failed 时仍返回 `result` 对象，请以退出码与 `result.status` 为准。

```bash
BIN=./target/debug/agenthub

# 诊断与 Agent 盘点
$BIN doctor
$BIN agents list

# 扫描（只读）
$BIN skills scan

# 导入（文件夹 / .zip / SKILL.md / Git）
$BIN skills import --path /path/to/my-skill
$BIN skills import --path /path/to/skill.zip
$BIN skills import --path /path/to/SKILL.md
$BIN skills import --git https://github.com/org/repo --ref main --skill-path skills/foo

# 列出库内技能
$BIN skills list

# 分发：先预览（退出码 2），确认后加 --yes
$BIN skills install <skill-id-or-slug> --agents codex,workbuddy --dry-run
$BIN skills install <skill-id-or-slug> --agents codex,workbuddy --yes

# 扫描发现 → 批量导入中央库（0.4.0）
# 先用 `skills scan` 生成最近一次扫描结果
$BIN skills adopt --dry-run                 # 预览将导入多少条（默认跳过只读来源）
$BIN skills adopt --agents codex,workbuddy --max 100 --yes
$BIN skills adopt --include-read-only --dry-run  # 显式包含 builtin/marketplace/workspace/connector

# 更新/漂移检查：生成计划（不写）
# 注意：仅有更新时 --dry-run 退出码 0；drift/missing/blocked/conflict 才 2
$BIN skills sync --dry-run
$BIN skills sync --yes

# 卸载：按 installation id（来自 skills list --json 的 installations[].id）
$BIN skills uninstall <installation-id> [<installation-id> ...] --dry-run
$BIN skills uninstall <installation-id> [<installation-id> ...] --yes

# 回滚最近一次可回滚操作（或指定 operation id）
$BIN skills rollback last
$BIN skills rollback <operation-id>

# 操作历史 / Profiles / 备份
$BIN operations list --limit 20
$BIN profiles list
$BIN backup create
$BIN backups list

# 健康与验证（第二轮新增）
$BIN health                         # 能力健康概览（verified/unverified/needs_attention/failed/not_deployed）
$BIN health --agents                # Agent 版本健康（只读）
$BIN health --agents --record       # 记录一次版本观测（首次为 baseline）
$BIN skills audit <skill>           # 静态安全审计；status=fail → 退出码 2
$BIN skills deps <skill>            # 依赖/环境诊断；needs_attention → 退出码 2
$BIN skills impact <skill> --to <version-id>   # 更新影响（默认 to=当前版本）
$BIN skills validate <skill> --agent codex --case "generate invoice PDF" --status passed \
  --notes "Codex 26.x" --evidence "log excerpt or link"

# MCP：列出、发现、分发（CLI 没有「创建 MCP 定义」命令；env 值不会进入 plan）
$BIN mcp list
$BIN mcp discover --agent codex
$BIN mcp distribute <server-id-or-name> --agents codex --dry-run
$BIN mcp distribute <server-id-or-name> --agents codex --yes
```

隔离测试（推荐先这样跑）：

```bash
export AGENTHUB_HOME=/tmp/agenthub-demo/home
mkdir -p "$AGENTHUB_HOME/.codex"
$BIN --home "$AGENTHUB_HOME" doctor
```

> 注意：`--home` 只隔离 Agent 目录与数据目录，**不会隐藏 `/Applications` 下真实安装的 app**；扫描可能列出本机真实 Agent。执行分发时显式指定 agent key，避免误写。

---

## v3.1 审批链（operations preview / approve / apply / recover）

v3.1 把外部写入拆成「计划 → 显式审批（绑定 plan hash、一次性 token、15 分钟 TTL）→ apply」。`operations preview` 只读；`operations approve` 打印的 token 只出现一次，数据库只存其 SHA-256。

```bash
BIN=./target/debug/agenthub

$BIN operations list --limit 20
$BIN operations preview <operation-id>          # planHash, approvalState, approvedBy, journal
$BIN operations approve <operation-id> --plan-hash <planHash>   # prints one-time token once
$BIN operations apply <operation-id> --token <token> [--idempotency-key KEY]
$BIN operations recover <operation-id>
```

- **调用者角色**：CLI 的 `operations approve` / `apply` 以 `CallerRole::Cli` 调用，审批记录为 `local-user(cli)`，并在 `operations preview` 中显示为 `approved by`；GUI/Tauri 审批记录为 `local-user(gui)`；旧的直接 API（`approve_operation` / `apply_operation_approved`）等价于 `Local`（`local-user`）。`Mcp` / `Remote` 调用者默认拒绝审批与 apply（在获取锁、读写状态或访问磁盘之前返回 `Blocked`）。
- **token 语义**：一次性、15 分钟 TTL、数据库只存 SHA-256；`approve` 绑定的 plan hash 与当前计划不一致、token 错误或过期都以退出码 4 失败。apply 成功后操作状态不再是 `planned`，同一 token 不能再次 apply；`--idempotency-key` 可让重试复用已存结果。
- **recover**：按 `operation_steps` journal 逆序恢复本操作写入且当前 hash 仍等于 `after_hash` 的目标；外部改动保留并报 `needs_manual_recovery`（退出码 5）。
- **失败输出**：`--json` 下成功/失败都使用共享 `ApiResult` 信封（`{ok, data|error, requestId}`）；失败信封写到 stderr，`error.code` 与退出码由同一分类产生。
- **退出码**：`0` 成功；`2` 部分成功；`3` 无效输入 / 不支持；`4` 计划过期 / 需要审批 / 审批过期 / token 错误；`5` 运行时失败 / 需要人工恢复（例如 `needs_manual_recovery`）。旧命令仍使用 `1` 作为通用失败。

---

## 外部工具集成（Engine API v1）

面向其他工具（技能管理器、IDE 插件、脚本）的稳定入口：`engine` 命令只生成计划，不写 Agent 目录；写入仍走上面的审批链。完整契约、Rust 嵌入示例与安全边界见 [INTEGRATION.md](INTEGRATION.md)。

```bash
$BIN --json engine info                         # contract / apiVersion / schemaVersion / 审批策略 / operations / 适配器摘要
$BIN --json engine request-skill --path <dir|zip|SKILL.md> --agents codex,workbuddy [--strategy copy|symlink] [--force]
$BIN --json engine request-mcp --server <id-or-name> --agents codex [--force]
$BIN --json engine rollback <operation-id|last>  # 成功/部分成功操作的回滚；拒绝覆盖外部修改
```

- 标准外部流程：`engine request-*` → `operations preview` → `operations approve --plan-hash` → `operations apply --token [--idempotency-key]` →（失败）`operations recover` /（成功）`engine rollback`。
- `engine request-skill` 复用导入 + 计划的语义（导入失败不入库；计划失败时已导入的版本保留，内容寻址幂等）；`engine request-mcp` 要求 MCP 定义已存在（CLI 暂无创建 MCP 定义入口，需 GUI 或 crate 的 `mcp_upsert` + `mcp_set_secret`）。
- 全部成功/失败输出走 `ApiResult` 信封；`engine rollback` 的退出码按回滚结果状态映射（0 成功 / 2 partial / 5 failed 或需要人工恢复）。

---

## 跨 Agent 协作底座（L1–L3，2026-12-24）

> 完整设计、安全边界与 handoff/验证字段见 [COLLAB.md](COLLAB.md)。

```bash
# 项目根（handoff 与项目级扫描都要求项目已登记）
$BIN projects list [--json]
$BIN projects add /path/to/project
$BIN projects remove /path/to/project

# L1：本地 MCP 工具端点（stdio JSON-RPC，供 Codex/DSH/ZCode 等作为 MCP client 启动）
$BIN mcp serve
$BIN mcp serve --project /path/to/registered-project

# L1：把 AgentHub 引导技能导入中央库并分发到指定 Agent（先计划，--yes 才写）
$BIN collab bootstrap --agents codex,zcode --dry-run
$BIN collab bootstrap --agents codex,zcode --yes
$BIN collab register-mcp --agents codex,zcode --dry-run   # 只检查/预览自身 MCP 端点定义（不写）
$BIN collab register-mcp --agents codex,zcode --yes       # 定义 agenthub MCP 端点并分发到目标 Agent

# L2：跨 Agent 交接单（写入 <project>/.agenthub/handoffs/<id>.json|md）
$BIN handoff new --project /path/to/project --goal "继续完成迁移" --from codex --to zcode \
  --status in_progress --topic migration-v5 --parent-id <上一份-handoff-id> \
  --done "解析器已完成" --changed-file "src/parser.rs" \
  --decision "保留旧 schema" --open-question "MCP 是否同步更新？" \
  --next-step "跑迁移测试" --verification "cargo test 通过"
$BIN handoff list --project /path/to/project [--json] \
  [--status in_progress] [--from codex] [--to zcode] [--topic migration-v5] \
  [--query "迁移"] [--limit 20]
$BIN handoff show <id> --project /path/to/project [--json]
# 说明：--topic 是任务线标签；--parent-id（别名 --parent）链接上一份交接并继承 topic；
#       handoff new --json / MCP write 返回顶层 similarHandoffs，提示更新已有交接而非重复新建。

# L3：跨 Agent 验证证据（verifier 可以是另一个 Agent；角色 implemented/reviewed/tested/verified）
$BIN skills validate <skill> --agent codex --verifier-agent dsh --role reviewed \
  --case "跨 Agent 复核" --status passed
```
