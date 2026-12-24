# 跨 Agent 协作底座（L1–L3）

> 状态基准：2026-12-25。代码：`crates/agenthub-core/src/collab.rs`、`service.rs`（handoff / verifier）、`db.rs`（SCHEMA_V5）、`crates/agenthub-cli/src/main.rs`（`mcp serve` / `handoff` / `collab bootstrap` / `projects` / `skills validate --verifier-agent`）。

## 0. 设计边界

- **本地优先**：不新增网络出站；MCP 端点是进程内 stdio JSON-RPC，不走 HTTP。
- **只读默认**：6 个工具里 4 个只读；唯一写项目文件的 `agenthub_handoff_write` 只能写已登记项目下的 `.agenthub/handoffs/`；`agenthub_request_change` **只生成计划**，绝不 approve/apply。
- **不运行 Agent、不执行 skill 脚本、不管理/运行第三方 MCP server**：AgentHub 仍不替用户启动 Agent；它只做“Agent 可调用的本地事实与协作入口”。
- **写 Agent 目录仍然只走事务**：`collab bootstrap` 走 `import_skill → plan_install → (--yes) apply`；没有任何旁路写入。
- **审计**：每次 MCP 工具调用写 `audit_events`（`collab.tool.call`）；handoff 写入另写 `collab.handoff.write`。审计只记工具名/成败/必要 id，不记录参数全文。审计写入会短暂重试 runtime lock（10×20ms）；若另一进程长时间持锁（如正在 apply），该次审计可能缺失，这是已知残余风险。
- **输入上限**：MCP 单条消息 ≤ 1 MiB（超限返回 `-32600`，流继续）；handoff 序列化后 ≤ 256 KiB（goal ≤ 4096 字符、单条列表项 ≤ 2048 字符、每类列表 ≤ 200 项、agent 名 ≤ 128 字符、topic ≤ 128 字符、parent 链 ≤ 512 层）。
- **并发**：MCP 工具遇到跨进程 `runtime lock` 忙时做有界重试（最多 25×40ms）；核心 `runtime::acquire` 仍保持“立即 Blocked、不排队”的契约。

## 1. L1 — 本地 MCP 端点（`agenthub mcp serve`）

```bash
# 只读入口（handoff 工具需要传已登记项目，或启动时用 --project 固定）
agenthub mcp serve
agenthub mcp serve --project /path/to/registered-project
```

- 传输：stdio，newline-delimited JSON-RPC 2.0（MCP 工具端点子集）。
- 支持方法：`initialize`、`notifications/initialized`（无响应）、`ping`、`tools/list`、`tools/call`。未知方法返回 JSON-RPC `-32601`。
- **协议版本**：仅声明支持 `2025-06-18`；客户端请求其他版本时协商返回 `2025-06-18`（不原样回显未知版本）。
- **消息上限**：单条 newline-delimited 消息 > 1 MiB 返回 JSON-RPC `-32600` 并继续处理后续消息。
- 工具错误以 `tools/call` 结果里的 `isError: true` 返回（不终止连接）；stdout 只输出 JSON-RPC，不输出人类日志。

| 工具 | 权限 | 说明 |
|---|---|---|
| `agenthub_agents` | 只读 | 列出适配器、检测状态、支持等级（L0–L4）、技能数、技能根、MCP 目标 |
| `agenthub_capabilities` | 只读 | 中央库技能与安装位置；可选 `agent_key` / `query` |
| `agenthub_health` | 只读 | 单个技能健康（`capability_id` 或 slug）或全量健康概览 |
| `agenthub_handoff_read` | 只读 | 按 `id` 读 handoff，或省略 `id` 列出 summaries；列表可选过滤 `status` / `from_agent` / `to_agent` / `topic` / `query` / `limit` |
| `agenthub_handoff_write` | 写项目文件 | 创建/更新 handoff；支持任务线字段 `topic` / `parent_id`；返回 `similarHandoffs` 提示可更新或续写的已有交接；项目必须在已登记 project roots 内 |
| `agenthub_request_change` | 仅生成计划 | `kind=install_skill`（`skill` + `agents`）或 `kind=distribute_mcp`（`server_id`/`name` + `agents`）；返回 `operationId`、`planHash`、`approvalRequired: true`、`nextSteps`，不写任何目标文件、不授予 approval token |

**人工批准链**：Agent 只能拿到 `operationId` + `planHash`；用户用 `agenthub operations preview/approve/apply` 或 GUI 完成审批。审批 token 不经过 MCP。

**引导技能**：`agenthub collab bootstrap --agents codex,zcode --yes` 会把内嵌的 `agenthub` 技能导入中央库并按事务分发到指定 Agent（`--dry-run` / 无 `--yes` 只打印计划）。规范源文件位于 `skills/agenthub/`：`SKILL.md`、`references/cli.md`、`references/change-flow.md`（版本 `1.1.0`）；`collab.rs` 构建时用 `include_str!` 嵌入这三个文件（单一来源），`ensure_bootstrap_skill` 在导入前把完整目录（含 `references/`）物化到数据目录。技能内容告诉 Agent 何时调用本 MCP、如何查阅命令速查与审批链，以及“不得直接改别的 Agent 配置 / 不得自行批准”。

**注册自身 MCP 端点**：`agenthub collab register-mcp --agents codex,zcode --yes` 创建/更新一个名为 `agenthub` 的 MCP 定义（command = 当前 CLI 二进制绝对路径，args = `["mcp","serve"]`），并经 `mcp_plan_distribute → apply` 写入目标 Agent 的 MCP 配置；不带 `--yes` / `--dry-run` 时不创建定义、不写配置，退出码 2。

## 2. L2 — Context Handoff

存储：`<project>/.agenthub/handoffs/<id>.json`（规范数据）+ `<id>.md`（人类可读渲染）。

字段（camelCase JSON）：

| 字段 | 说明 |
|---|---|
| `id` | `ho-<uuid>`；更新时必须匹配 `[A-Za-z0-9_-]{1,96}`，禁止路径分隔符 |
| `goal` | 必填，下一个 Agent 要完成什么 |
| `status` | `in_progress` / `blocked` / `ready_for_review` / `done`（默认 `in_progress`） |
| `from_agent` / `to_agent` | 必填 / 可空；`from_agent` 匹配本机 Agent key 时自动记录其当前版本 `from_agent_version` |
| `topic` | 可空，≤ 128 字符；同一任务线的分组标签（对应“Topic = 上下文边界”） |
| `parent_id` | 可空，同一任务线上一份 handoff 的 id；必须存在于本项目，禁止自引用与循环 |
| `done` / `changed_files` / `decisions` / `open_questions` / `next_steps` / `verification` | 字符串数组；全部可空 |
| `created_at` / `updated_at` | 系统时间；更新保留 `created_at` |

**任务线（topic / parent_id，2026-12-25 追加）**：

- `topic` 把多份交接串成一条任务线（例如 `avatar-gen`）；`parent_id` 记录接力来源，形成可追溯的链路。
- 新建时若省略 `topic` 且给了 `parent_id`，自动继承父 handoff 的 `topic`；更新时省略 `topic` / `parent_id` 保留原值。
- 校验：`parent_id` 必须指向本项目已存在的 handoff；自引用、祖先环（如 A→B 后再把 A 的 parent 设为 B）、已有环链都会被拒绝，拒绝时不写入任何文件。校验在持有 write_lock + runtime lock 时进行。
- 兼容：handoff 是项目内文件（不是 SQLite 行），新增字段均带 serde 默认值——**不需要 DB schema 迁移**，旧 handoff JSON 读取后 `topic` / `parentId` 为 `null`。
- 列表过滤：`HandoffListFilter`（`status` / `from_agent` / `to_agent` / `topic` / `query` / `limit`），字符串匹配不区分大小写，`query` 覆盖 id / goal / topic / agents；`status` 取值不合法或 `limit = 0` 直接报错。
- 相似提醒：写入后返回 `similarHandoffs`（CLI JSON / MCP 结果顶层字段，不写入 handoff 文件）——命中规则为 goal 归一化后相等、非平凡 goal（≥ 6 字符）互相包含、或同 topic 下仍有未完成 handoff（`status != done`）；最多 5 条，排除自身。用于提示“更新已有 handoff（带 `id`）而不是重复新建”。

**未实现**：跨项目 handoff 检索 / 全文 search 索引（当前只对单个已登记项目做文件级过滤）；topic 重命名或批量归档。

CLI：

```bash
agenthub projects add <project-dir>            # 必须先登记；GUI Settings 同样可加
agenthub handoff new --project <dir> --goal "..." --from codex --to zcode \
  [--topic avatar-gen] [--parent-id <prev-handoff-id>] \
  --done "..." --changed-file "..." --decision "..." --open-question "..." \
  --next-step "..." --verification "..."
agenthub handoff list --project <dir> [--json] [--status <s>] [--from <agent>] \
  [--to <agent>] [--topic <topic>] [--query <text>] [--limit <n>]
agenthub handoff show <id> --project <dir> [--json]
```

`handoff new --json` 输出 handoff 字段以及顶层 `similarHandoffs` 数组；人类可读输出会打印类似 `Similar handoff(s) already exist — consider updating one with --id ...` 的提示。

安全：项目必须位于已登记 project roots 内（`authorize_project` 用 canonicalize 防止 `..` 跳出）；`.agenthub` 与 `.agenthub/handoffs` 任一级为 symlink 或解析后逃出规范化项目根时返回 `Blocked`，symlink handoff 文件不读不列（`handoff_dir_checked` / `reject_symlinked_handoff_file`，0.6.0）；写入持 write_lock + runtime lock；CLI `handoff new` 在 runtime 忙时做 25×40ms 有界重试；JSON 与 Markdown 分别原子写，Markdown 写失败时回滚 JSON（硬崩溃在两次 rename 之间仍可能留下过期 MD，JSON 是权威数据、MD 是派生视图）；不读 Agent 会话日志、不写敏感内容，文档明确提醒不要把密钥写进 handoff。

**未实现（刻意留白）**：从源 Agent 会话日志自动提取上下文——需要各 Agent 会话格式证据，当前未做；由 Agent 通过 `agenthub_handoff_write` 主动写或人工写。**未实现**：GUI handoff 时间线（Tauri 已有 `handoff_list/read/write` 命令，界面待接）。

## 3. L3 — Cross-agent Verification

`validation_runs` 在 SCHEMA_V5 增加三列（v4 行保持兼容）：

- `verifier_agent_id`：产出证据的 Agent（可与 `agent_id` 目标 Agent 不同）
- `verifier_agent_version`：记录证据时该 verifier Agent 的最新已记录版本
- `verifier_role`：`implemented` / `reviewed` / `tested` / `verified`（默认 `verified`）

记录方式：

```bash
agenthub skills validate <skill-or-slug> --agent codex \
  --verifier-agent dsh --role reviewed --case "cross-agent review" --status passed
```

行为：

- `ValidationRun` 返回 `verifierAgentId/Key/Name`、`verifierAgentVersion`、`verifierRole`、`stale`。
- **`stale` 计算**：`verifier_agent_version` 与该 verifier Agent 的最新记录版本不同即为 stale（版本未知时不猜测，视为非 stale）。
- **健康推导**（`validation.rs::derive_health`）：stale 证据不参与通过判定；健康原因里会显示“存在 N 条过期验收证据（验证所用 Agent 已升级，需重新验证）”。
- **`agent_health`**：`AgentHealth.staleValidationCount` 统计该 Agent 作为 verifier 的过期 passed 证据，并在 notes 里提示重新验证。
- 未知 verifier role / 不存在的 verifier agent 在 `record_validation` 阶段直接拒绝。

## 4. 测试与验证状态

- `crates/agenthub-core/tests/collab.rs`（19 项）：handoff 创建/更新/列表/渲染/审计、项目授权与路径穿越拒绝、MCP 初始化/tools/list、工具调用与审计、handoff 默认项目、request_change 只规划不写入不审批、bootstrap 幂等与事务部署、跨 Agent 验证 provenance/staleness/健康降级/非法输入拒绝；输入上限、超长消息拒绝且流继续、协议版本协商、Markdown 写失败回滚 JSON、atomic_write 拒绝覆盖目录、runtime lock 短暂时 MCP 工具重试、读工具审计重试；2026-12-25 追加：task-line（topic 继承 / parent 链接 / 自引用与循环拒绝 / 过滤 / 相似提示 / 旧 handoff 文件兼容）与 MCP task-line/过滤/similarHandoffs/非法 limit/缺失 parent 测试；0.6.0 追加：`.agenthub` / `handoffs` symlink 与 symlink handoff 文件拒绝测试。
- `crates/agenthub-cli/tests/collab_cli.rs`（7 项）：`projects add` + `handoff new/list/show` 进程级契约、`handoff` 任务线/过滤/相似提示进程级契约、`collab bootstrap` 干跑/`--yes`、`collab register-mcp` 定义并分发自身 MCP 端点（含幂等重跑）、`mcp serve` stdio 握手、`skills validate --verifier-agent/--role`、10 路并发 CLI handoff 重试（0.6.0）。
- 迁移测试更新：SCHEMA_V5、v5 新列、v4→v5 备份（handoff 新增 task-line 字段是 JSON 文件字段，不涉及 schema 迁移）。
- **隔离端到端验证脚本**：`./scripts/collab_verify.sh`（17 项 PASS，2026-12-25 追加 task-line/过滤/相似提示检查；历史记录见 [proposals/COLLAB_VERIFY_2026-12-24.md](proposals/COLLAB_VERIFY_2026-12-24.md) 与 [proposals/PRODUCTION_READINESS_COLLAB_2026-12-24.md](proposals/PRODUCTION_READINESS_COLLAB_2026-12-24.md)）——真实 CLI 二进制 + 临时 `AGENTHUB_HOME`/项目，覆盖目录、bootstrap 干跑与部署、register-mcp 自身端点定义与分发、handoff JSON/MD、task-line 继承与 parent 校验、列表过滤/limit/similarHandoffs、MCP stdio 握手与 6 工具、request_change 只规划、人工 approve/apply 闭环、跨 Agent 验证与模拟 verifier 升级后的 stale 降级、6 路并行 MCP handoff 写入、超限消息拒绝。
- **未验证**：真实 Agent（Codex/DSH/ZCode 等）通过各自 MCP 客户端连接本端点的端到端行为（当前验证由真实 stdio 子进程 + 协议级客户端驱动）；需要在真实主机上按适配器逐一验证后，才能把“支持”写成已验证。
