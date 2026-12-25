# AgentHub 安全设计

> 状态基准：2026-10-20。以 `crates/agenthub-core/src/util.rs`、`skill.rs`、`ops.rs`、`mcp.rs`、`src-tauri/src/lib.rs`、`src-tauri/tauri.conf.json` 的实现为准。
> 标记：**已验证** = 代码实现存在且本次阅读/实测确认；**未验证** = 代码存在但缺少运行验证；**未实现** = 无代码。
> 2026-12-25 增补：控制强度分级、CallerRole 审批面、撤销与恢复入口（记录见 `docs/proposals/ORCA_LESSONS_2026-12-25.md`）。

---

## 0. 安全立场

1. **Local First，无云端**：没有账号、遥测、云同步；网络访问只发生在用户主动使用 Git 导入时，由本机 `git` 完成（`skill.rs:462-505`）。核心 crate 不依赖任何 HTTP 客户端（`Cargo.toml`/`crates/agenthub-core/Cargo.toml` 无 reqwest/hyper 等）。
2. **默认不破坏**：不覆盖非 AgentHub 拥有的目标；每次外部写入前先快照；失败逆序恢复；删除只针对已记录的安装。
3. **能力诚实**：未验证的适配器能力标 `Unverified`/`VerificationRequired`，不假装可用（见 [ADAPTER-SPEC.md](ADAPTER-SPEC.md)）。
4. **凭据不是内容**：MCP env 值与 headers 值只存 macOS Keychain，数据库只存 key 名；分发计划 payload 已剥离 env 与 headers 值、执行时从 Keychain 重建。secret 写入 Keychain 走 `security -i` stdin 通道，不经进程 argv（含引号/换行的值回退 argv，见 §5）。快照仍是明文复制（见 R4）。
5. **数据库不是密钥库**：Library、备份、快照、SQLite 都按普通用户文件保护，没有额外加密。

> 重要：AgentHub 目前**不是 App Sandbox 应用**，没有 entitlements、没有代码签名/公证配置、没有内置提权。它以当前用户权限运行，能读写用户可访问的任意路径——安全边界依赖「路径白名单 + 事务 + 用户确认」，而不是操作系统沙箱。这是 MVP 的明确限制。

## 0.1 控制强度分级（确定性执行 / 环境依赖 / 仅提示 / 非目标）

> 目的：把「代码强制、可回归测试」「依赖环境、尚未实测」「只是提示/约定」「明确不做」分开写，避免把提示或环境假设当成安全保证。**除表 A 外，其余均不构成安全保证（not a guarantee）。** 本节思路见 `docs/proposals/ORCA_LESSONS_2026-12-25.md` 切片 C。

### 表 A：确定性执行（代码强制，可回归测试）

| 控制 | 实现与行为 | 代码 / 测试 |
|---|---|---|
| preflight 校验，失败零写入 | apply 在获取库锁与任何磁盘写入之前逐项检查：目标必须是绝对路径且有父/文件名；`Conflict` 无 `force` 直接拒绝；Create/Replace/Remove 与计划 `current_hash` 不符拒绝（MCP 条目按条目 hash）。任一 preflight 校验失败，整次 apply 返回错误且零写入。 | `ops.rs::Executor::apply`、`preflight`（约 186/379 行起） |
| plan hash 绑定审批 | `plan_digest` 只取计划的语义 payload（target/action/strategy/currentHash/desiredHash/capabilityId/versionId/agentId/agentKey/installKind/configKey/scope/payload），排序后做 canonical JSON 的 SHA-256；warning/diff 等 UI 字段不参与。approve 与 apply 都校验 plan hash。 | `ops.rs::plan_digest`；`contract.rs::canonical_sha256` |
| 一次性 approval token + TTL | token 由两个 UUIDv4 拼接生成，只返回调用方一次；DB 只存 SHA-256（`approval_token_hash`），比对用常量时间比较；`APPROVAL_TTL_MINUTES = 15`，过期拒绝；apply 后操作离开 `planned`，同一 token 无法重放。 | `ops.rs::new_approval_token` / `approval_token_hash` / `approval_is_expired` / `APPROVAL_TTL_MINUTES`；`service.rs::apply_operation_approved_locked` |
| 审批调用者角色默认拒绝 | `CallerRole::{Local, Cli, Gui}` 为可信本地面；`Mcp` / `Remote` 在获取任何锁、读写状态或访问磁盘之前返回 `Error::Blocked`。core 契约映射为 `PERMISSION_DENIED`；CLI 的 v3.1 approve/apply 上下文把审批/过期族的 `Blocked`/`Conflict`（approve 还包括 `ExternalModification`）归类为 `PLAN_STALE`（退出码 4）。 | `model.rs::CallerRole::is_trusted_local`；`service.rs::approve_operation_as` / `apply_operation_approved_as`；见下文「审批调用者角色」 |
| CAS 外部修改拒绝覆盖 | apply preflight 拒绝与计划 hash 不符的 Create/Replace/Remove；回滚时 skill 目录目标被外部修改则返回 `ExternalModification`、拒绝覆盖；自动补偿只撤销仍等于本操作写入 hash 的目标，否则停止并标记 `needs_manual_recovery`；`recover` 只恢复当前 hash 仍等于 `after_hash` 的步骤。 | `ops.rs::preflight`、`undo_item`、`recover`；`service.rs` 回滚/恢复入口 |
| 跨进程互斥 | `runtime.rs` 对 `<data_dir>/runtime.lock` 加 advisory `flock`，修改类 service 入口持有、只读入口不加锁；flock 随进程崩溃由 OS 自动释放，锁文件永不 unlink（避免 unlink 竞争）。Executor 另持 `<library_root>/.agenthub.lock` 串行化库写入。 | `runtime.rs::acquire`；`ops.rs::acquire_lock`；`crates/agenthub-core/tests/runtime_lock.rs` |
| 快照 / 回滚 / journal 恢复 | apply 前对每个目标快照（目录复制 / 文件复制 / symlink 目标记录 / absent 记录）；失败逆序补偿；`operation_steps` 持久化 journal，`recover` 按 journal 逆序恢复本操作写入且未被外部改动的目标；同一 operation 只能回滚一次。 | `ops.rs::snapshot_target` / `rollback` / `recover`；`service.rs::recover_operation` |
| 凭据仅存 Keychain，计划剥离 | env 与 header 值只写 macOS Keychain（service `com.agenthub.mcp`）；DB 与计划 payload 只保留 key/header 名；执行时从 Keychain 重建完整条目并校验条目 hash；写入 Keychain 默认走 `security -i` stdin（含引号/反斜杠/换行的值回退 argv，属残余风险）。 | `mcp.rs::set_secret` / `get_secret` / `apply_config_item`；`tests/mcp.rs` |
| 诊断导出脱敏 | 导出时 URL 去掉 query/fragment/userinfo，仅留 `scheme://host[:port]/path`；stdio argv 中常见 secret flag（`--api-key`/`--token`/`--secret`/`--header` 等）的后随值或 `flag=value` 值替换为 `[REDACTED]`（启发式，不识别自定义 flag）；路径把 `$HOME` 前缀折叠为 `~`。 | `redact.rs::redact_url` / `redact_args` / `fold_home`；`crates/agenthub-core/tests/safety_fixes.rs` |
| 导入边界与原子写 | zip：条目数 ≤ 4000、解压总量 ≤ 100MB、拒绝 NUL/路径穿越/绝对路径/symlink 条目、规范化后必须仍在解压根内；原子写使用临时文件 + fsync + rename（目录 staging + rename，symlink 建后校验）。 | `skill.rs`（`MAX_ARCHIVE_*`）；`util.rs::atomic_write` / `copy_dir` |
| 验证层只读/确定性/不联网/不执行脚本 | 静态审计与依赖诊断只读文本/目录，不执行 skill 脚本、不联网；只有白名单 runtime 探测会执行 `--version`（2s 超时）；规则固定排序、无 AI 评分、无随机。 | `audit.rs` / `deps.rs`（见 §3.4） |
| 审计日志与事件 | JSONL `operations.log` 只记 ts/event 与非敏感字段（operationId/kind/status/items/force/error/hash 等），不记 secret；DB `audit_events` 记 actor/event_key/operation_id/脱敏 JSON，`operation.approved` 与 `operation.apply` 记 `callerRole`、`planHash` 与 actor 标签。 | `ops.rs::audit_log`；`service.rs::approve_operation_as` / `apply_operation_approved_locked`；`tests/v31_operations.rs` |

### 表 B：环境依赖 / 未验证（代码存在但证据不足）

| 项 | 现状 |
|---|---|
| symlink 支持 | `SymlinkSupport` 按 adapter 标 `Supported` / `Unverified` / `Unsupported`（仅 DSH 标 `Supported`，其余多数为 `Unverified`）；Agent 状态另有 `VerificationRequired`（未验证仍可安装，见 R7）；真实 Agent 是否跟随/正确处理 symlink 未逐一实测。 |
| 真实 Keychain 正向写入 | `set_secret` 代码存在（`security -i` 优先），但正向写入缺少自动化/本机实测证据；缺失时计划 blocked 有验证。 |
| 真实 MCP 目标写入 | 写配置与条目 hash 回读逻辑存在，真实 Agent 配置文件的端到端写入未作为自动化测试验证。 |
| GUI XSS 自动化测试 | 渲染不使用 `v-html` 且 CSP 限制脚本，但尚无自动化注入测试（仅人工运行验收）。 |
| 非 macOS | symlink 实现与 Keychain 仅支持 macOS；Windows/Linux 未验证，MVP 仅 macOS Apple Silicon。 |
| 签名 / 公证 | `.app` / `.dmg` 已产出但未签名、未公证，分发给他人前需完成 Developer ID + notarization。 |
| 并发中断 / 磁盘满 | runtime lock 与恢复逻辑存在，但没有故障注入测试；kill 中断、ENOSPC 等场景未验证。 |

### 表 C：仅提示 / 约定（不能当作安全保证）

| 项 | 说明 |
|---|---|
| SKILL.md 本身是提示词 | 内容是给 Agent 的指令；恶意 skill 可以指示 Agent 读文件、联网或执行命令。AgentHub 只负责分发，不约束 Agent 运行时行为。 |
| 静态审计是启发式 | 覆盖已知高危模式，非完备；混淆、动态生成、二进制 payload 可能漏报，也可能误报。finding 只能辅助判断，不能作为安全证明。 |
| 人工验证证据是用户输入 | `validations_record` 的 notes/evidence 不做真实性、防伪或来源校验；manual passed 只是人工声明。 |
| UI 警示文案只是 UX | 「未验证」「凭据写入警告」「需要重启」等提示只是提醒；除非有对应代码 gate，否则不阻断写入。 |
| Git 仓库来源不校验签名 | `skills import --git` 只做浅克隆并删除 `.git`，不验证 commit 签名、作者或来源可信度。 |
| 提示词里的规则只是建议 | 写在 `SKILL.md` 里的「不要直接改其他 Agent 配置」「不要存 secret」「不 merge/draft」等规则，如果没有代码强制，就只是对遵守者的约定，不是安全边界。 |

### 非目标（Non-goals）

- 没有 App Sandbox / entitlements，应用以当前用户权限运行，可读写该用户可访问的任意路径。
- 不提权，不使用 sudo / 授权弹窗。
- 不防同用户恶意进程：同一用户下的进程可以绕过 AgentHub 直接读写目标文件或访问 Keychain。
- 不阻止 Agent 绕过 AgentHub 直接改文件：Agent 自身拥有用户权限，AgentHub 的事务与审计只覆盖经过它的写入。
- 快照、备份、SQLite 数据库不加密，按普通用户文件权限保护。
- 不做网络防护 / DLP：不拦截 Agent 或 skill 的网络行为；只保证 AgentHub 自身不新增出站（唯一例外是用户显式触发的 `git clone`）。
- 不存储模型 prompt / 模型 API Key（MCP 凭据只作为 Keychain 引用，见 §5）。

> **除表 A 外，其余均不构成安全保证（not a guarantee）。** 表 B 依赖具体环境/Agent 版本，表 C 只是提示与约定；非目标是明确不提供的保护。

### 审批调用者角色（CallerRole，2026-12-25）

`model.rs` 新增 `CallerRole { Local, Cli, Gui, Mcp, Remote }`（snake_case 序列化）；`is_trusted_local()` 仅 `Local`/`Cli`/`Gui` 为真，`actor_label()` 分别为 `local-user`、`local-user(cli)`、`local-user(gui)`、`mcp-caller`、`remote-caller`。

| 入口 | 传入角色 | 记录 / 展示 |
|---|---|---|
| CLI `agenthub operations approve` / `apply` | `Cli` | `approved_by = local-user(cli)`；`ApprovalGrant.callerRole = "cli"`；`operations preview` 显示 `approved by` |
| Tauri/GUI `operations_approve` / `operations_apply_approved` | `Gui` | `approved_by = local-user(gui)`；`callerRole = "gui"` |
| 旧的直接 API `approve_operation` / `apply_operation_approved` | `Local` | `approved_by = local-user`；`callerRole = "local"` |
| `Mcp` / `Remote` | — | 在获取锁、读写状态或访问磁盘之前返回 `Error::Blocked`（不产生任何写入） |

- 返回结构与展示：`ApprovalGrant` 增加 `callerRole`（`caller_role`）；`OperationView` 增加 `approvedBy`（来自既有 `approved_by` 列），`operations preview` 会打印 `approved by` 与 journal。
- 审计：`operation.approved` 与新增的 `operation.apply` 事件都记录 actor 标签，JSON 中带 `callerRole`、`planHash`（`operation.approved` 还带 `approvedBy`、`expiresAt`）。
- 诚实的边界：`approved_by` 复用既有 `operations.approved_by` TEXT 列（存标签字符串），**不需要 schema 迁移**；`callerRole` 在 grant 与审计 JSON 中是结构化枚举。角色标签是审计/归属信息，**不是密码学身份**——由调用入口在进程内传入，无法抵御已被完全控制的同用户进程伪造角色。旧 `apply_operation`（CLI `--yes` 快捷流）仍自动签发票据并记 `local-user(yes)` / `local-user(force)`，审计事件为 `operation.auto_approved`。
- 回归测试：`crates/agenthub-core/tests/v31_operations.rs`（`caller_roles_gate_approval_and_apply_and_are_audited`、`gui_and_local_approval_labels_are_distinct`）；CLI 契约 `crates/agenthub-cli/tests/v31_contract.rs` 断言 `callerRole == "cli"`。

---

## 1. 资产与信任边界

| 资产 | 位置 | 敏感度 | 谁可读 |
|---|---|---|---|
| Agent 技能目录 | `~/.codex/skills`、`~/.trae-cn/skills`… | 中（可含脚本/提示词） | 当前用户、Agent 本身 |
| Agent MCP 配置 | `~/.codex/config.toml`、`~/Library/Application Support/Trae CN/User/mcp.json`… | **高（可能含 token/headers）** | 当前用户、对应 Agent |
| Keychain 中的 env 值 | macOS Keychain `com.agenthub.mcp` | **高** | 当前用户（Keychain 授权） |
| AgentHub 数据库 | `~/.agenthub/agenthub.db` | 中高（路径、安装记录、MCP headers、计划 JSON） | 当前用户 |
| 技能库/快照/备份 | `~/.agenthub/{library,snapshots,backups}` | 中高（快照可能复制了含 token 的配置） | 当前用户 |
| 导入暂存 | `~/.agenthub/staging` | 中（解压后的第三方内容） | 当前用户 |

**信任边界**：

- **可信**：AgentHub 自身代码、编译进二进制的 11 个 adapter、本机 `git`、`/usr/bin/security`。
- **不可信**：导入的 zip/Git 仓库/文件夹内容、项目级 skill 目录（可能来自陌生仓库）、Agent 配置文件的当前内容（可能被外部改过）、Agent 写入后的运行时行为。
- **半可信**：用户选择的中央库目录、自定义 skill 根（必须校验绝对路径；当前未校验是否位于白名单内）。

---

## 2. 威胁模型

| # | 威胁 | 攻击面 | 已实现控制 | 剩余风险 |
|---|---|---|---|---|
| T1 | **恶意 zip**（路径穿越、zip bomb、符号链接、超大文件） | `skills import --path *.zip` | 条目数 ≤ 4000；解压总量 ≤ 100MB；NUL 路径拒绝；symlink 条目拒绝；`..`/绝对路径（含 `//`、盘符）拒绝；规范化后必须仍在解压根内（`skill.rs:373-472`、`skill.rs:438-460`、`MAX_ARCHIVE_*` 见 `skill.rs:19-21`） | 未限制压缩比（但有 100MB 解压上限）；导入后可用静态审计发现已知高危模式，但审计不是完备扫描 |
| T2 | **符号链接逃逸** | 导入目录/库内容/部署目标/项目 handoff | `hash_dir` 拒绝指向技能根之外的 symlink（`util.rs:65-109`）；`copy_dir` 拒绝复制逃逸链接（`util.rs:199-234`）；`remove_path` 用 `symlink_metadata` 不跟随（`util.rs:183-197`）；部署后校验 symlink 解析在库内（`ops.rs:479-521`）；**项目 handoff**：`.agenthub` / `.agenthub/handoffs` 任一级为 symlink 或解析后逃出规范化项目根即 `Blocked`，symlink handoff 文件不读不列（`collab.rs::handoff_dir_checked` / `reject_symlinked_handoff_file`，0.6.0） | 目标 Agent 是否跟随 symlink 未逐一验证（只有 DSH 标 `Supported`）；symlink 安装本身可能把库路径暴露给 Agent |
| T3 | **路径穿越 / 任意目标写入** | 计划注入、自定义根、MCP target | 目标必须绝对路径且有父/文件名（`ops.rs` preflight）；自定义根必须绝对路径；归档路径规范化；**白名单断言**：`AgentHub::validate_plan_targets` 在 approve 与 apply 前校验目标位于该 agent 的 adapter 安装根 / 自定义 skill 根 / MCP 目标 / 已记录的 installation（`service.rs`，0.6.0） | 自定义 skill 根允许用户登记任意绝对路径（显式配置，属用户决策）；同用户进程若篡改数据库并同时伪造根配置不在防护边界内 |
| T4 | **外部篡改**（用户/IDE 在预览后改了文件） | Skill/MCP 目标 | 计划记录 `current_hash`/`entry_hash`；preflight 拒绝 Create/Replace/Remove 与预期不符的目标；回滚拒绝覆盖操作后被修改的目标（`ops.rs:200-292`、`ops.rs:697-710`） | MCP 已改为按条目 hash 比较（`ops.rs:220-260`）；本次测试以非 force 通过 |
| T5 | **凭据泄露（落库/落盘/日志）** | env/headers、快照、备份、进程参数 | env 值只进 Keychain（`mcp.rs:22-105`）；DB 的 `mcp_definitions.env_keys` 只有 key 名；**分发计划 payload 已剥离 env 值**，执行时才从 Keychain 重建（`mcp.rs:883-890`、`mcp.rs:1111-1122`）；审计日志只记 id/路径/hash（`ops.rs:24-44`） | headers 值只存 Keychain、DB 行只存 header 名（值已置空），计划 payload 同样剥离；`security -i` stdin 模式避免 argv 暴露（引号/反斜杠/换行值回退 argv，属残余风险）；快照/备份仍复制含 token 的配置文件且不加密 |
| T6 | **并发写入** | GUI + CLI 同时操作 | 进程内 `write_lock`；修改类 service 入口持有 `runtime.lock`（flock，进程崩溃自动释放）；apply/rollback 另有 `<library_root>/.agenthub.lock`；SQLite WAL + busy_timeout=5s；MCP 工具环与 CLI `handoff new` 对 runtime 忙做 25×40ms 有界重试（0.6.0） | 锁为立即失败（不排队）；超过重试窗口的并发写仍返回 `Blocked`（无损坏、需重试）；只读操作不加锁 |
| T7 | **不可信 Git 仓库** | `skills import --git` | 仅接受 https/http/ssh/git@/file:///绝对路径；浅克隆 `--depth 1 --no-tags`；删除 `.git`；不递归 submodule；`GIT_TERMINAL_PROMPT=0`、`GIT_ASKPASS=true`（`skill.rs:462-505`） | 不校验签名/来源；不限制仓库大小；`git` 本身及全局 config 可信；导入内容可能含恶意提示词/脚本，AgentHub 不执行但会分发 |
| T8 | **UI 注入（XSS/危险链接）** | 技能详情、MCP 原始 JSON、路径 | SKILL.md 用自定义块解析 + 文本插值，**不使用 `v-html`**（`src/lib/markdown.ts`）；Tauri CSP `script-src 'self'`、`style-src 'unsafe-inline'`（`tauri.conf.json`）；外部链接通过 `opener` 打开官方 URL（均为 adapter 静态 https 常量；0.6.0 起 `openExternal` 仅允许 `https:` 协议） | 页面已落地但未做运行时注入验证；`style-src 'unsafe-inline'` 是 Tailwind/内联样式需要；未来若渲染 HTML 或用户 URL 需重新评估 |
| T9 | **恶意/损坏配置** | Skill frontmatter、MCP JSON/TOML、Agent 配置 | YAML 解析失败 → 该技能 invalid，不中断其他扫描；JSON/TOML 解析失败 → **拒绝覆盖**（`mcp.rs:213-216`、`mcp.rs:236-241`）；SKILL.md ≤1MB；正文 >100KB 给 warning | 解析器本身（serde-saphyr/serde_json/toml_edit）的漏洞属于依赖风险；未做 fuzz |
| T10 | **误写真实 Agent 目录** | 首次使用、测试 | 默认 UI 预览 + 确认；CLI 默认只打印计划（`--yes` 才执行）；测试应使用 `AGENTHUB_HOME`/`--home` | `--home` 不隐藏 `/Applications`，真实 app 仍会被检测；验证不充分时仍可能向 `~/.claude/skills` 等未验证根写入（Claude/Cursor 为 `VerificationRequired` 但允许安装） |
| T11 | **静态审计漏报/误报** | 第三方 skill 的脚本/提示词 | 确定性规则覆盖 spec/脚本高危/凭据/网络/权限/引用/依赖；finding 可解释、有 severity/category/path/suggestion；不执行脚本、不联网、无 AI 评分 | 规则是启发式，混淆/动态生成/二进制 payload 可能漏报；也可能误报；**不能当作完备安全证明** |
| T12 | **人工证据被夸大/伪造** | `validations_record` 的 notes/evidence | 证据绑定 capability version + agent；只有 manual passed 可贡献 verified；UI 明确「人工证据，不是自动通过」；操作写 JSONL 审计 | notes/evidence 是用户输入，AgentHub 不做真实性/防伪证明；不能用于对外安全认证 |
| T13 | **Agent 版本探测错误/缺失** | `.app`/CLI `--version` | `plutil`→XML→`mdls` 兜底；CLI 2s 超时；失败返回 None 不猜测；首次 baseline 不算变更 | 非标准 bundle/CLI、权限或格式差异可能无版本；版本变化只提示重新扫描/验证，不自动阻断 |

---

## 3. 已实现控制（按执行顺序）

### 3.1 导入阶段

| 控制 | 实现 | 说明 |
|---|---|---|
| 只接受明确来源 | `ImportSource` 枚举 | 文件夹/单文件/zip/Git/Agent 目录；CLI 额外做 `.zip`/`.md` 判定（`agenthub-cli/src/main.rs:839-883`） |
| 解压边界 | `skill.rs:373-460` | 见 T1 |
| 暂存隔离 | `StagingDir` | 所有导入先落 `staging/staging-<uuid>`，Drop 清理（`skill.rs:341-369`） |
| frontmatter 校验 | `read_skill_dir`（`skill.rs:98-233`） | 必须有 `name`/`description`；name ≤64、desc ≤1024 给 warning；SKILL.md ≤1MB 硬限制 |
| 内容哈希 | `hash_dir`（`util.rs:65-109`） | 排序后的相对路径 + 文件字节 + 链接目标；用于去重与漂移 |
| 不执行内容 | 全流程 | 不运行 skill 脚本、不执行 zip 内文件、不运行 Git hooks（clone 不触发） |

### 3.2 规划阶段

- 目标路径由 adapter 的 `install_roots` 或用户 custom root 拼接 slug（`service.rs:982`、`service.rs:1081-1108`）。
- 对每个目标计算当前 hash，与记录/期望比较，产生 `create/replace/noop/conflict/blocked`（`service.rs:986-1039`、`mcp.rs:890-922`）。
- 计划完整落库，CLI/GUI 展示目标、哈希、警告、重启提示；包含 blocked/conflict 时 CLI 拒绝执行（`agenthub-cli/src/main.rs:531-565`）。

### 3.3 执行阶段（ops）

| 控制 | 实现 |
|---|---|
| 路径合法性 | 绝对路径 + 有父/文件名（`ops.rs:215-230`） |
| 冲突确认 | `Conflict` 无 `force` 直接拒绝（`ops.rs:231-238`） |
| 外部修改 | Create/Replace/Remove 与计划 hash 不符则拒绝（`ops.rs:239-258`） |
| 跨进程锁 | `<library_root>/.agenthub.lock`（`ops.rs:35-46`、`ops.rs:92`、`ops.rs:754`） |
| 快照 | 目录复制/文件复制/链接目标记录/absent 记录（`ops.rs:564-638`） |
| 原子写 | 目录：staging + rename；symlink：先建链接再校验；MCP 文件：临时文件 + fsync + rename（`util.rs:236-294`） |
| 写后校验 | SKILL.md 存在 + hash 匹配 + symlink 指向库内（`ops.rs:479-521`）；MCP 回读条目 hash（`mcp.rs:1098-1106`） |
| 失败补偿 | 逆序 undo 已成功项（`ops.rs:135-166`） |
| 回滚保护 | 只允许 success/partial；同一操作只能回滚一次；目标被外部修改则拒绝覆盖（`ops.rs:666-679`、`ops.rs:717-760`） |

> 审批链（plan hash → 一次性 token → `CallerRole` 门禁）与撤销/恢复入口见 §0.1 与「撤销与恢复入口」；跨进程 runtime lock 见 §3.8。

### 3.4 验证平台安全边界（Validation Platform）

| 控制 | 实现 | 说明 |
|---|---|---|
| 不执行 skill 脚本 | `audit.rs`/`deps.rs` 只读文本/目录 | 只有白名单 runtime 探测会执行 `--version`（2s 超时） |
| 不联网 | 验证层无网络客户端 | 远程域名只做静态字符串识别 |
| 确定性 | 规则 + 固定排序 | 无 AI 评分、无随机；finding 可复现 |
| 有界扫描 | 单文件 4MB、超大 5MB、文件 300、引用 20、每规则 20 | 防止病态目录拖垮 UI/内存 |
| symlink 不跟随 | `read_text_limited`/审计只按 symlink 元数据处理 | 逃逸链接报 `security.symlink_escape` |
| 凭据值脱敏 | `scan_secrets` 只记录类型/行号；含凭据行 snippet 替换为 `[line contains a credential; value redacted]` | finding/operations/logs 均不应出现原值（有回归测试） |
| 人工证据语义 | `validation_runs` 绑定版本+Agent；`derive_health` 安全优先 | 不自动把人工 passed 当安全通过；audit fail/deps needs_attention 仍覆盖 |
| 审计日志 | `capability.audit` / `capability.validation` JSONL 只记 id/version/status/case | notes/evidence 不写入 operations/logs |

### 3.5 MCP 配置安全

- **格式损坏拒绝覆盖**：写入前解析失败 → 报错，不写（`mcp.rs:213-216`、`mcp.rs:236-241`）。
- **只改目标条目**：读全量 → 替换/删除该 key → 写回；未知键保留；TOML 保留注释与其他表（`mcp.rs:203-300`）。
- **不删除整份文件**：移除单条 entry 不 `remove_file`。
- **Keychain**：`/usr/bin/security` 固定路径；service `com.agenthub.mcp`；account `<server_id>/<key>`；只允许设置已声明的 `env_keys`（`service.rs:1884-1897`）。
- **用户可见风险**：分发带 env 的 server 时，计划项含 warning「值会被写入 Agent 配置文件」（`mcp.rs:926-931`）。

### 3.6 诊断导出脱敏边界（2026-10-29 更新）

`agenthub diagnostics`（`export_diagnostics`，`service.rs`）导出 doctor / agents / mcpServers / dashboard / skillSummary。脱敏规则与边界：

- **URL 查询串与 fragment 一律剥离**：MCP `url` 只保留 `scheme://host[:port]/path`（`redact.rs: redact_url`），`?token=...`、`#...` 与 userinfo（`user:pass@`）不进入导出。
- **stdio `args` 启发式脱敏**：`--api-key/--token/--secret/--header/-H` 等标志的**后随值**及 `--token=<值>` 内联形式替换为 `[REDACTED]`（`redact.rs: redact_args`）。启发式按常见标志名匹配，**不识别自定义 flags**——残余风险：用户以非常规 flag 传秘密时不会被脱敏。
- **主目录路径折叠**：导出 JSON 中所有字符串值的 `$HOME` 前缀折叠为 `~`（`fold_home_paths`），不泄露用户名与目录布局。
- **Header/env 值本来就不导出**：headers 掩码为 `••••••`、env 只导 key 名、token 只存 Keychain；skill 内容不导出（仅 total 计数）。
- **测试**：`crates/agenthub-core/tests/safety_fixes.rs::diagnostics_export_redacts_url_and_argv_secrets_and_home_paths` 覆盖 URL query、argv secret 与路径折叠。
- **注意**：分发写入目标 Agent 配置文件的 MCP 条目**不脱敏**（那是功能本身）；脱敏只发生在诊断导出边界。

### 3.7 备份与恢复边界（2026-10-29 更新）

- **备份 = 元数据库快照（VACUUM INTO）+ manifest（含 SHA-256）**，目录与文件权限收紧为 0700/0600（`library.rs: restrict_owner_permissions`）。**不包含**：library/skills 内容文件（内容寻址；恢复 DB 后若 library 目录损坏需重新导入/安装，`plan_install` 会报 `library copy is missing`）、Keychain 中的 header/env secret（换机即丢）、Agent 原生配置目录。恢复能力以产品内「备份/恢复」页面说明为准。
- **恢复序列**：manifest/SHA-256 校验 → 只读 `integrity_check` → 自动 safety backup → 原子换文件（先 drop 活连接、清 WAL/SHM）→ 失败自动回滚 safety 副本（`service.rs: restore_backup`）。
- **残余风险**：恢复窗口内进程被 kill 可能留下需手工恢复的状态；恢复只挡 AgentHub 自身进程，外部 `sqlite3` 直连不在防护范围。备份默认在 `~/.agenthub/backups/`，若用户把 library_root 指到同步盘，备份会随同步扩散（已收紧权限，仍建议用户自行排除）。

### 3.8 跨进程互斥（2026-10-29 更新）

- `runtime.rs` 的 runtime lock（flock on `<data>/runtime.lock`）覆盖所有修改类入口：apply / rollback / backup / restore / recover / import / scan-import / settings / library-root 迁移 / profile 增删改 / MCP 增改导入 / 计划持久化（`persist_plan`）/ 校验记录 / 项目根设置 / agent 记录同步（仅在检测到变化时升级为加锁写入）。
- **锁文件永不删除**（unlink-on-release 会让两个进程同时"持有"锁——`tests/runtime_lock.rs::releasing_the_lock_must_not_unlink_the_lock_file` 回归）；flock 随进程死亡自动释放，残留的零长度 lock 文件无害。
- **已知限制**：`AgentHub::open` 仍会执行一次幂等的初始化写入（schema migrate、seed defaults/profiles、首次 agent 检测），受 runtime lock 保护但意味着"首次打开"不是纯只读操作；只读列表路径在稳态下不写库、不加锁。

### 3.5 Tauri/前端边界

- 命令层只暴露固定 73 个命令（`src-tauri/src/lib.rs`；目录见 `docs/contract/COMMAND-CATALOG.md`，由 `crates/agenthub-core/tests/surface_contract.rs` 生成并校验 1:1 注册），全部经过 `AgentHub`，不提供任意 shell/文件读写命令。
- Tauri capabilities 仅 `core:default`、`opener:default`、`dialog:default`（`src-tauri/capabilities/default.json`）。
- CSP：`default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'`；无远程脚本。
- 文件选择用 dialog 插件；打开链接/路径用 opener，目标来自 adapter 的固定官方 URL 或用户选择的路径。
- Markdown 渲染：自定义解析器 + 文本插值，杜绝 `v-html`（`src/lib/markdown.ts`）。

---

## 4. 权限最小化

| 维度 | 现状 | 评价 |
|---|---|---|
| 进程权限 | 普通用户，无 root | 合理 |
| 读取范围 | 仅 adapter 声明的 skill 根 + MCP 配置文件 + 用户选择目录 | 基本最小；WorkBuddy 扫描根不含凭据目录 |
| 写入范围 | 安装根 / MCP target / 库目录 / 快照 / 备份 / 已登记项目 handoff | approve/apply 前有 `validate_plan_targets` 白名单断言（adapter 安装根、自定义 skill 根、MCP 目标、已记录 installation）；handoff 写入限制在规范化项目根内且拒绝 symlink |
| 网络 | 默认 0；仅 Git 导入时调用本机 git | 合理 |
| Keychain | MCP env 与 headers；按 `server/key` 与 `server/header/name` 命名 | 写入走 `security -i` stdin，不经 argv（特殊字符回退 argv） |
| 后台常驻 | 无 watcher、无定时任务 | 无额外攻击面 |
| 自动更新 | 无 | 无供应链更新面 |

---

## 5. 数据流与凭据处理（无云端）

```text
用户选择来源
  → staging（本地临时）
  → 校验/哈希
  → library/skills/<slug>/<hash12>（本地，明文）
  → installations（SQLite，本地）
  → 计划（SQLite operations.plan，本地）
  → 目标 Agent 目录（本地，快照在 snapshots/）

MCP env 值：
  UI 输入 → /usr/bin/security add-generic-password（Keychain）
        → 计划阶段：payload 剥离 env（不落 SQLite 明文）
        → 执行时 get_secret → 写入目标 Agent 配置文件（明文，Agent 需要）
审计日志：
  <library>/logs/operations.log ← 仅 id/kind/status/hash/error，不含 secret
```

**没有**任何数据被发送到 AgentHub 服务器、分析服务或第三方；`git clone` 是唯一出站连接（用户显式触发）。

### 5.1 凭据处理规则（目标态）

1. 数据库只存 `env_keys`（key 名）与 `credential_refs`（引用）——**已实现（env）**。
2. headers 值应视为凭据：0.5.0 起只存 Keychain，DB 与计划均不含其值（见 §6.2）。
3. 日志不得包含 env/headers 值；当前 JSONL 审计只写 id/kind/status/hash/error，不写 secret（见 §6.4）。
4. 备份/快照应排除凭据文件；当前**没有排除**——快照是整目录/整文件复制。
5. UI 只显示 key、不显示 value；MCP 列表展示 `envKeys`，详情页应只显示「已设置/未设置」（`SecretState`）。

### 5.2 本次实测的凭据相关行为

- `mcp_upsert` 后，`mcp_definitions.env_keys` 保存 `["SMOKE_MISSING_KEY"]`；Keychain 未设置时 `mcp_secret_states` 返回 `present=false`，分发计划把目标标为 `Blocked`（临时 home 实测）。
- **已修复**：计划阶段用空 env 构建 `PlanItem.payload`（`mcp.rs:883-890`、`mcp.rs:959`），`operations.plan` 不再含 env 值；执行时 `apply_config_item` 从 Keychain 重建完整 entry（`mcp.rs:1111-1122`），并据此校验 entry hash。

---

## 6. 剩余风险与用户确认点

### 6.1 高风险（需在 UI 明示）

| # | 风险 | 证据 | 建议/状态 |
|---|---|---|---|
| R1 | ~~MCP env 值进入 `operations.plan`~~ **已修复** | plan/apply 均从 Keychain 重建 | 计划 payload 不含 env |
| R2 | ~~headers 明文入库/入配置~~ **已修复（0.5.0）** | headers 值只存 Keychain，DB 行只存 header 名（值置空）；计划 payload 剥离 headers，执行时重建；`list_servers` 自动迁移存量明文行；视图返回掩码值 | 写入目标 Agent 配置文件时仍为明文（Agent 协议所需，UI 已警示） |
| R3 | ~~`security` argv 暴露 secret~~ **已修复（0.5.0）** | 默认走 `security -i` stdin 模式（已实测），secret 不出现在 argv；含引号/反斜杠/换行的值无法被 `security -i` 词法解析，**回退 argv 模式**（残余风险） |
| R4 | **快照/备份含明文凭据** | `snapshot_target` 整文件复制；`create_backup` 复制 DB | 备份目录应与库同权限保护；文档与 UI 应提示「快照可能含配置中的 token」 |
| R5 | ~~MCP 非 force 被误报外部修改~~ **已修复** | `ops.rs:220-260`、`mcp.rs:1002-1060` | MCP preflight 改为按条目 hash；移除计划记录当前条目 hash。回归测试通过 |
| R6 | ~~白名单根最终断言缺失~~ **已修复（0.6.0）** | `AgentHub::validate_plan_targets`（`service.rs`）在 approve/apply 前校验 adapter 安装根 / 自定义 skill 根 / MCP 目标 / 已记录 installation；`tests/v31_operations.rs::apply_rejects_tampered_plan_target_outside_allowed_roots` | 自定义根仍由用户显式设置 |
| R7 | **VerificationRequired 仍可安装** | `service.rs:966-968` | Claude Code/Cursor 会在未验证时写入 `~/.claude/skills`/`~/.cursor/skills`；UI 必须强提示或禁用 |
| R8 | **Windows/Linux 无验证** | 全部 `std::os::unix::fs::symlink`；Keychain 仅 macOS | 非 macOS 上可能直接失败；MVP 仅支持 macOS Apple Silicon |
| R18 | ~~项目 handoff 目录 symlink 逃逸~~ **已修复（0.6.0）** | `.agenthub` / `handoffs` 任一级 symlink 或解析后逃出项目根返回 `Blocked`；symlink handoff 文件不读不列；`tests/collab.rs::handoff_refuses_symlinked_project_directories_and_files` | 同用户进程若直接绕过 AgentHub 写项目文件不属本边界 |

### 6.2 中风险

| # | 风险 | 说明 |
|---|---|---|
| R9 | 静态审计是启发式 | 规则覆盖已知模式，但不是完备安全证明；混淆/动态生成/二进制 payload 可能漏报；UI 应展示 finding 与「非保证」说明 |
| R10 | 未签名 Git 仓库 | 只做浅克隆，不校验 commit 签名/来源可信度 |
| R11 | 导入大小上限 | zip 100MB / 4000 条目；单个 SKILL.md 1MB；无单文件上限（总解压上限覆盖） |
| R12 | 并发锁策略 | 0.5.0 起修改类 service 入口（import/settings/MCP/profiles/validation/plans/handoff）均持 runtime lock；0.6.0 为 CLI `handoff new` 增加 25×40ms 有界重试；锁不排队，超时仍返回 `Blocked` |
| R13 | GUI 已人工运行验收 | 隔离 home 下 Dashboard/onboarding 正常（见 ACCEPTANCE-REPORT）；仍无自动化注入/XSS 测试 |
| R14 | 依赖供应链 | 2026-12-25 起 `scripts/osv_audit.py` 对 `Cargo.lock` + `pnpm-lock.yaml` 做 OSV 扫描并纳入 CI；已升级 serde_json 1.0.157 / rusqlite 0.44（libsqlite3-sys 0.41）/ zip 9.10.1 / tokio 1.55 / url 2.5.9 / tao 0.38 / cookie 0.18.4 / vue-i18n 11.6 / vite 8.4.6；`scripts/osv-allowlist.json` 记录 3 条豁免（zbus_names / zvariant / zvariant_derive，仅 Linux 传递依赖，macOS 构建不编译）；chrono→time、serde_yaml→serde-saphyr 已完成迁移 |
| R16 | 验证证据不可防伪 | `notes/evidence` 为用户输入；只能作为人工证据，不能作为安全认证；后续可加 hash/附件 |
| R17 | Agent 版本探测依赖 bundle/CLI | 非标准打包/输出格式可能导致未知；不猜测，不自动阻断 |
| R15 | 签名/公证 | 0.4.0 `.app`/`.dmg` 已产出并安装；未签名/未公证；分发给他人前需完成 Developer ID + notarization |

### 6.3 用户确认点（产品必须保留）

1. **每次写入前显示计划**：目标路径、动作、哈希、策略、警告、需要重启的 Agent。
2. **强制覆盖需显式勾选**：conflict/force 场景（CLI `--force`，UI 复选框）。
3. **凭据写入警告**：分发带 env 的 MCP 时提示值会进入目标配置文件。
4. **symlink 未验证警告**：目标 Agent 的 symlink 支持为 `Unverified` 时默认 copy 或明确提示。
5. **VerificationRequired 警告**：Claude Code/Cursor 的安装入口需提示「未验证」。
6. **Keychain 不可用**：`keychainAvailable=false` 时禁用 env 保存并说明原因。
7. **中央库迁移**：切换库路径前提示「会复制现有内容到新目录」。
8. **备份/快照说明**：提示包含配置文件副本，可能含敏感值。

### 6.4 日志脱敏（已实现 JSONL 审计）

`<library_root>/logs/operations.log` 以 JSONL 记录：

- `import`：capabilityId / slug / version / hash；
- `operation.start`：operationId / kind / items / force；
- `operation.finish`：operationId / status / items；
- `operation.failed`：operationId / error；
- `capability.audit`：capabilityId / version / kind / status / risk；
- `capability.validation`：capabilityId / version / agentId / status / case。

实现：`ops.rs:24-44`；调用点 `ops.rs:117`、`ops.rs:198`、`ops.rs:235`、`service.rs:853`。

- **原则**：只记录 id、路径、哈希、错误类别；**不记录** env/headers 值、Keychain 输出、SKILL.md 正文。
- **现状**：审计日志已覆盖导入与 operation 生命周期；仍无通用 tracing/文件日志，错误细节以 `operations` 表为准。
- **注意**：`operation.failed` 记录 error 字符串；当前错误消息不含 secret，但未来新增错误分支需继续遵守脱敏规则。

---

## 6.5 状态标记（已验证 / 未验证 / 已知限制）

- **已验证**：zip 边界、symlink 逃逸拒绝、原子写、快照/回滚、外部修改检测、Keychain 存储与缺失 blocked、损坏配置拒绝覆盖、MCP env 计划脱敏、JSONL 审计；**静态审计不执行脚本/不联网/凭据脱敏**；**人工证据语义与健康状态机**（安全优先、旧版本失效）；Rust 272 项 / 前端 16 文件 103 项测试（2026-12-25）、真实 Mac validator/adapter/adopt 验收；Engine API v1 的 request 命令不写 Agent 目录、错误仅写 stderr 且零写入（`tests/engine_api.rs` core 4 + CLI 4）。
- **未验证**：真实 Keychain 正向写入、真实 MCP 配置写入、GUI 自动化注入测试、并发/中断/磁盘满、非 macOS、签名/公证（DMG 已产出）；静态审计未做 fuzz/对抗样本全量评估。
- **已知限制**：目标 Agent 配置文件中的 env/headers 为明文（协议所需）、`security -i` 特殊字符回退 argv、快照/备份含凭据且不加密、应用未沙箱/未签名、签名/公证未验证；静态审计是启发式、人工证据为用户输入；见 §0.1/§6/§7。
- **守卫/回归入口（2026-12-25 增补）**：`crates/agenthub-core/tests/surface_contract.rs`（core 无 Tauri/HTTP 依赖、Tauri 命令定义与 `generate_handler!` 1:1、命令体为薄 `state.run*` 包装、`operations_approve` / `operations_apply_approved` 传 `CallerRole::Gui`、`docs/contract/COMMAND-CATALOG.md` 生成式比对）；审批角色回归 `crates/agenthub-core/tests/v31_operations.rs` 与 `crates/agenthub-cli/tests/v31_contract.rs`。2026-12-25 验证：`./scripts/cargo.sh test -p agenthub-core -p agenthub-cli` 272 通过 0 失败（含 `engine_api` core 4 + CLI 4）；`./scripts/cargo.sh clippy --workspace --all-targets -- -D warnings`、`./scripts/cargo.sh check -p agenthub`、`pnpm typecheck`、`pnpm test`（16 文件 103 项）通过。

## 撤销与恢复入口（2026-12-25）

| 入口 | 覆盖什么 | 限制 |
|---|---|---|
| 回滚：Tauri `operations_rollback` / CLI `skills rollback`（`last` 或 `<operation-id>`；service `rollback_operation`） | 逆序恢复该 operation 的快照（目录/文件/symlink/absent），并恢复 DB 安装记录 | 仅 `success`/`partial` 可回滚；同一操作只能回滚一次；skill 目录目标被外部修改则拒绝覆盖；`rollback`/`backup`/`import`/`scan` 类不可回滚 |
| CLI `operations recover <op>` / Tauri `operations_recover`（service `recover_operation`） | 按 `operation_steps` journal 逆序续作/补偿（`ops.rs::Executor::recover`）：当前 hash 等于 `before_hash` 记 noop，等于 `after_hash` 时恢复快照 | 只处理 `failed`/`partial`/`needs_manual_recovery`/`running`；目标被外部改动（hash 既不等于 before 也不等于 after）时保留现状并报 `needs_manual_recovery`（CLI 退出码 5），不自动覆盖 |
| CLI `backup restore <id>` / Tauri `backups_restore`（service `restore_backup`） | 校验备份 id/manifest/SHA-256 → 只读 `integrity_check` → 自动 safety backup → 原子替换 DB → 失败回滚 safety 副本 | 只恢复元数据库；不含 library 内容文件、Keychain secret、Agent 原生配置（见 §3.7）；恢复窗口内进程被 kill 可能需手工恢复 |
| MCP secret 删除 / 轮换（Tauri/service `mcp_delete_secret` / `mcp_set_secret`） | 只影响 Keychain 引用（`com.agenthub.mcp` 的 account）；后续分发重建条目时使用新值或缺失状态 | **不会**回收已写入目标 Agent 配置文件的明文 env/header 值；已分发出去的副本需在 Agent 侧重新分发/手动清理。CLI 无对应 secret 命令 |
| 审批撤销 | —（没有显式入口） | 审批一次性 + 15 分钟 TTL；没有「撤销未过期审批」的命令/API，计划变更或过期后需重新审批。MCP 端点不暴露 approve/apply（`agenthub_request_change` 只规划不执行），`Mcp`/`Remote` 角色默认拒绝 |
| 全局撤销 | —（没有） | 没有全局「一键撤销所有分发」；没有遥测/云侧撤销（本产品无云端） |

## 7. 安全验收清单

- [ ] 恶意 zip 夹具：`../escape`、绝对路径、symlink 条目、>4000 条目、>100MB 解压 → 全部被拒绝且不写目标。
- [ ] 含逃逸 symlink 的技能目录导入 → `hash_dir`/`copy_dir` 报 blocked。
- [ ] 计划生成后外部修改目标 → apply 报 `ExternalModification`；`--force` 时先快照再覆盖。
- [ ] 回滚时目标被外部修改 → 回滚该项失败、整次 `partial`，不覆盖外部修改。
- [ ] MCP 分发带 env：Keychain 缺失 → blocked；设置后 → 计划含 warning；写入后配置文件含值（已知风险，需产品确认）。
- [ ] MCP 配置文件语法损坏 → 拒绝覆盖，原文件字节不变。
- [ ] 并发：GUI 与 CLI 同时 apply → `.agenthub.lock` 串行，不交叉写。
- [ ] Keychain 拒绝授权 → 错误可读、不泄露值、不写坏配置。
- [x] UI：隔离 home 下 onboarding/Dashboard 正常（截图见 [ACCEPTANCE-REPORT.md](ACCEPTANCE-REPORT.md)）；XSS 自动化测试仍未覆盖。
- [x] 真实 Mac：导入 → 分发 → 扫描 inSync → 更新 → 回滚 → 卸载 → 备份/doctor 全流程通过（副本见 `scripts/real-acceptance.sh`）。
- [x] 0.4.0 DMG 已产出（`AgentHub_0.4.0_aarch64.dmg`，3.97 MiB）并覆盖安装 `/Applications`；[ ] 签名/公证待完成。
- [x] 静态审计：含 `curl|sh`/`sudo`/`rm -rf /`/`eval`/硬编码密钥的 fixture → fail，且操作/日志/数据库不出现密钥原值（回归测试）。
- [x] 健康状态机：安装未验证 → unverified；audit fail + manual passed → needs_attention；当前版本全部 Agent manual passed → verified；旧版本失败不影响当前版本（11 个单测）。
- [x] DB v2：真实 `~/.agenthub` v1→v2 迁移成功，五张新表存在（真实 Mac 验证）。
- [x] Agent 版本：真实 Mac 读出 6 个 Agent 版本；首次 baseline；同秒 rowid 排序回归测试。
- [ ] GUI 静态审计/验证证据页面的人工注入测试（页面已运行验收，XSS 自动化未覆盖）。
- [ ] 无网络：断网时除 Git 导入外全部功能可用。

---

## 8. 交叉链接

- 威胁对应的写入实现：[ARCHITECTURE.md §3](ARCHITECTURE.md)
- 验证平台安全边界：[VALIDATION.md](VALIDATION.md)
- 适配器能力与未验证项：[ADAPTER-SPEC.md](ADAPTER-SPEC.md)
- 数据落库位置与敏感字段：[DATA-MODEL.md §7](DATA-MODEL.md)
- 测试隔离与安全场景：[TEST-PLAN.md](TEST-PLAN.md)
- 本机证据与脱敏规则：[compat-evidence/README.md](compat-evidence/README.md)
