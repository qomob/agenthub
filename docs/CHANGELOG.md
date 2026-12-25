# 更新日志

本项目遵循「没有验证过的能力不写成已提供」的原则；版本号从 `0.1.0` 起。

## Unreleased

### Added

- **外部引擎 API v1（Engine API）**：把事务引擎开放给其他工具复用（其他技能管理器 / IDE 插件 / 脚本 / Agent）。
  - 新增 `crates/agenthub-core/src/engine.rs`：`ENGINE_CONTRACT = "agenthub.engine"`、`ENGINE_API_VERSION = "1"`、`EngineInfo`（contract / apiVersion / engineVersion / schemaVersion / home+dataDir+libraryRoot / approvalTtlMinutes / trusted+denied caller roles / transports / operations 目录 / adapters 摘要）、`EngineSkillRequest` + `EngineSkillPlan`、`EngineMcpRequest`、`EngineRollback`；`AgentHub::{engine_info, resolve_agent_ids, engine_request_skill, engine_request_mcp, engine_rollback}`。`request-*` 只导入/写库并生成待审批计划，**不写 Agent 目录**；实际写入仍走 `approve_operation_as` + `apply_operation_approved_as`（planHash 绑定、一次性 token、CAS、回滚/恢复）。
  - 新增 CLI 命令（4 个，全部输出 `ApiResult` 信封）：`agenthub engine info`、`agenthub engine request-skill --path <dir|zip|SKILL.md> --agents ... [--strategy] [--force]`（`--git`/`--ref`/`--skill-path`/`--version-label`/`--notes` 复用导入参数）、`agenthub engine request-mcp --server <id|name> --agents ... [--force]`、`agenthub engine rollback <operation-id|last>`；`engine` 命令与 `operations preview|approve|apply|recover` 共同构成外部工具的标准契约：request → preview → approve → apply → recover/rollback。
  - `Database::schema_version()` 访问器（`PRAGMA user_version`）。
  - 新增 `docs/INTEGRATION.md`：三种接入形态（CLI JSON / Rust crate / MCP）、统一信封与退出码、skill 与 MCP 标准流程、Rust 嵌入示例、安全边界、版本兼容策略、回归证据。README / CLI.md / ARCHITECTURE.md 同步；`docs/contract/COMMAND-CATALOG.md` 重生成（CLI 52 → 56 个命令）。
  - 测试：`crates/agenthub-core/tests/engine_api.rs`（4）与 `crates/agenthub-cli/tests/engine_api.rs`（4）覆盖契约元数据、仅通过 CLI `--json` 的 request→preview→approve→apply→rollback 全流程、未审批拒绝写入、未知 agent/server 的 `INVALID_INPUT` 分类与“错误只写 stderr、零写入”、MCP 分发计划。
  - 已知边界：`engine request-mcp` 仅支持已存在的 MCP 定义（CLI 仍无 MCP 创建/凭据入口，需 GUI 或 crate 的 `mcp_upsert` + `mcp_set_secret`）；`agenthub-core` 尚未发布到 crates.io，嵌入方需 git/path 依赖；签名/公证仍为 P0 遗留。

## 0.6.0 — 2026-12-25

### Security / Fixed（2026-12-25 上线审计整改）

- **Handoff 项目边界 symlink 防护**：`collab.rs` 新增 `handoff_dir_checked` / `reject_symlinked_handoff_file`；`.agenthub`、`handoffs` 任一为 symlink 或解析后逃出规范化项目根即返回 `Blocked`；读取时跳过 symlink 文件、写入前拒绝 symlink 目标。回归测试 `tests/collab.rs::handoff_refuses_symlinked_project_directories_and_files`。
- **计划目标白名单断言**：新增 `AgentHub::validate_plan_targets`（`service.rs`），在发放审批 token 与执行 apply 前校验每个非 blocked 计划项的目标位于 adapter 安装根 / 用户自定义 skill 根 / MCP 目标 / 已记录的 installation 之内；不满足返回 `Blocked`。测试 `tests/v31_operations.rs::apply_rejects_tampered_plan_target_outside_allowed_roots`。
- **崩溃残留 staging 清理**：copy 安装的 staging 目录改为确定性命名 `.agenthub-staging-<operationId>-<index>`；`Executor::recover` 清理崩溃遗留的 staging 目录并记入 diagnostics。测试 `recover_removes_orphan_copy_staging_directory`。
- **CLI 并发 handoff 重试**：`agenthub handoff new` 在 runtime lock 忙时做 25×40ms 有界重试（与 MCP 工具环一致）；10 路并发 CLI 进程测试 `concurrent_cli_handoffs_retry_runtime_lock`。
- **依赖安全升级**：`serde_json` 1.0.157、`rusqlite` 0.44 / `libsqlite3-sys` 0.41（bundled SQLite ≥ 3.54）、`zip` 9.10.1、`tokio` 1.55.0、`url` 2.5.9、`tao` 0.38.0、`cookie` 0.18.4；`chrono` 迁移为 `time` 0.3（本地日期 / RFC3339 / 路径时间戳），`serde_yaml`（unsafe-libyaml）迁移为 safe-Rust 的 `serde-saphyr` 3；前端 `vue-i18n` 11.6.0、`vite` 8.4.6、`@tauri-apps/*` 对齐 Rust crate 版本，`pnpm.overrides` 固定 `glob` 14.0.9 / `minimatch` 11.0.22 / `semver` 7.8.6 / `parse5` 8.1.1。新增 `scripts/osv_audit.py` 与 `scripts/osv-allowlist.json`（CI 门禁；仅保留 3 条 Linux-only 未维护传递依赖豁免：zbus_names / zvariant / zvariant_derive）。
- **CLI 随桌面应用分发**：`src-tauri/tauri.conf.json` 配置 `bundle.externalBin: ["binaries/agenthub-cli"]`，`pnpm sidecar`（`scripts/prepare-sidecar.sh`）构建并暂存 CLI；`.app/Contents/MacOS/agenthub-cli` 随 DMG 提供 `mcp serve`、`collab bootstrap`、`collab register-mcp`、`handoff`、`projects` 等命令。
- **CI 与验收脚本**：新增 `.github/workflows/ci.yml`（前端 typecheck/test/build、Rust core+CLI 测试、surface_contract、`clippy --workspace --all-targets -- -D warnings`、Tauri check、三个验收脚本、OSV 审计）；`v31_acceptance.sh`/`stack_acceptance.sh` 的 schema 断言更新为 v5；`v31_acceptance.sh` 默认不再读取真实 `~/.agenthub`，仅 `AGENTHUB_ACCEPTANCE_COPY_REAL_DB=1` opt-in，副本使用 0700 目录、检查后立即删除。
- **CLI JSON `applied` 语义**：`skills install/uninstall`、`mcp add/distribute`、`collab bootstrap` 等只在操作 `Success` 时输出 `"applied": true`；partial/failed 为 `false`，以退出码与 `result.status` 为准。测试 `failed_install_reports_applied_false_and_failed_status`。
- **日志保留**：`audit_events` 保留最新 20,000 行（按 rowid 保留最近插入）；`logs/operations.log` ≥ 5 MiB 轮转为 `operations.log.1`（只保留一份轮转文件）。测试 `audit_events_are_pruned_to_retention_limit`、`operations_log_rotates_at_threshold`。
- **Clippy 清零**：`CliError` 的 `ApiFailure` 装箱，修复 `result_large_err` 等全部告警；`cargo clippy --workspace --all-targets -- -D warnings` 通过。
- **文档与合规**：更新 `SECURITY.md` / `ROADMAP.md` / `ARCHITECTURE.md` / `PRD.md` / `TEST-PLAN.md` 中过时的「备份恢复未实现 / target_within_roots / 视图数」表述；新增 `scripts/gen_licenses.py`，生成 `docs/THIRD_PARTY_NPM.txt`（91 个生产包）与 `docs/THIRD_PARTY_RUST.txt`（482 个 crates.io 包）；`.gitignore` 增加 `src-tauri/binaries/`、`/docs/promotion/`、`/.workbuddy/`。
- **尚未解决（P0，明确留待后续）**：macOS 代码签名与 Apple notarization（仍为 adhoc 签名；公开分发前必须完成）。

### Added

- **审批调用者角色 `CallerRole`（2026-12-25 追加）**：`model::CallerRole::{Local, Cli, Gui, Mcp, Remote}`；只有本地可信面（Local/Cli/Gui）可 `approve_operation_as` / `apply_operation_approved_as`，`Mcp`/`Remote` 在读写任何状态前返回 `Blocked`（`PERMISSION_DENIED`）。`ApprovalGrant.callerRole`、`OperationView.approvedBy`（`local-user(cli|gui)`，复用既有 `approved_by` 列，无 schema 迁移）；审计事件 `operation.approved` 与新 `operation.apply` 带 `callerRole`。CLI 固定传 `Cli`、Tauri 命令固定传 `Gui`、兼容入口 `approve_operation`/`apply_operation_approved` 为 `Local`；`operations preview` 打印 `approved by`。顺带修正 MCP `request_change` 的下一步提示 `--hash` → `--plan-hash`。测试：`tests/v31_operations.rs` +2（角色门禁与审计标签）、CLI `v31_contract.rs` 断言 `callerRole=cli`。
- **边界与命令面守卫（2026-12-25 追加）**：新增 `crates/agenthub-core/tests/surface_contract.rs`：core 不得依赖 Tauri/HTTP 客户端、`#[tauri::command]` ↔ `tauri::generate_handler!` 1:1 且全部为 `state.run*` 薄封装、`operations_approve`/`operations_apply_approved` 必须传 `CallerRole::Gui`；生成并逐字校验 `docs/contract/COMMAND-CATALOG.md`（73 Tauri 命令 + 52 CLI 命令；`UPDATE_CONTRACT_CATALOG=1` 重生成）。
- **自带协作技能仓库化（2026-12-25 追加）**：`skills/agenthub/SKILL.md` + `references/cli.md` + `references/change-flow.md` 为唯一来源，`collab.rs` 用 `include_str!` 嵌入（无内联副本），`collab bootstrap` 一并物化 `references/`；技能版本 1.1.0。
- **文档导航与安全边界（2026-12-25 追加）**：`docs/ARCHITECTURE.md` 新增 §8.4 变更路由表与 §8.5 dispatch 端到端轨迹；新增目录级 `AGENTS.md`（core src / adapters / CLI / src-tauri）与根 `First Class Citizens`；`docs/SECURITY.md` 新增 §0.1 控制强度分级（确定性执行 / 环境依赖 / 仅提示 / 非目标）、CallerRole 说明与撤销/恢复入口表；`docs/CLI.md` 增 v3.1 审批链章节；设计记录见 `docs/proposals/ORCA_LESSONS_2026-12-25.md`（只借鉴 Orca 模式，无第三方代码/素材）。
- **handoff 任务线与检索（2026-12-25 追加）**：`Handoff` / `HandoffSummary` / `HandoffWriteRequest` 增加 `topic`（≤128 字符任务线标签）与 `parent_id`（上一份 handoff id；省略 topic 时从 parent 继承，更新时省略保留原链接；parent 必须存在，拒绝自引用 / 祖先环 / 已有环链，父链上限 512；`topic` 与 `parent_id` 随写入审计）。`handoff list` 与 MCP `agenthub_handoff_read` 支持 `status` / `from_agent` / `to_agent` / `topic` / `query` / `limit` 过滤（`HandoffListFilter`；非法 status 与 `limit=0` 报错）；`handoff new --json` 与 MCP `agenthub_handoff_write` 返回顶层 `similarHandoffs`（goal 归一化相等、≥6 字符互相包含、或同 topic 未完成；排除自身，最多 5 条），人类输出给出更新提示。旧 handoff JSON 无新字段仍可读取（文件存储，**无 schema 迁移**）。Tauri `handoff_list` 接受可选 `filter`，TS 类型与 API 同步。测试：核心 `tests/collab.rs` 15→18 项（任务线/继承/循环拒绝/过滤/相似提示/旧文件兼容 + MCP 参数与错误）；CLI `collab_cli.rs` 5→6 项；`scripts/collab_verify.sh` 15→17 项 PASS。
- **适配器目录 11 → 40**：新增 29 个声明式适配器（`crates/agenthub-core/src/adapters/declarative.rs`）：
  - P0：Gemini CLI、OpenCode、GitHub Copilot CLI、Cline、Goose、Crush、Kimi Code、MiniMax Code、CodeBuddy CLI、Qoder CLI、Qoder CN、Qwen Code、iFlow CLI
  - P1：Antigravity、Grok Build、Pi、Oh My Pi、Hermes Agent、OpenClaw、Windsurf、Kiro CLI、Droid、Amp、OpenHands、Warp、Kilo Code、Roo Code、Continue
  - P2：Shared Agent Skills（`.agents` 共享根通用适配器）
- **支持等级 `SupportLevel`（L0–L4）**：`AgentView.supportLevel` 与 CLI `agents list` / Agents 页面显示；L0 检测 / L1 扫描 / L2 技能部署 / L3 MCP / L4 真机验证。声明式适配器真机验证前为 `VerificationRequired` 且最高 L3，`verified: false` 不可能到 L4。
- **MCP 声明**：Gemini CLI、Qoder/Qoder CN、Kimi Code、MiniMax Code、CodeBuddy CLI（按首存在路径解析）、Qwen Code、OpenCode（typed schema）、Copilot CLI（含 `type: local`）、Grok Build（TOML）、Pi、Oh My Pi、Antigravity、Kiro CLI、Windsurf（`serverUrl`）均声明了 codec 受支持的 MCP 目标；YAML/JSON5 系（Goose/Hermes/Continue/OpenClaw）暂不声明，计划阶段明确 blocked 并说明原因。
- **Claude Code / Cursor 升级**：从 reserved 占位升级为正式适配器（`Installed`、L3），补全项目级 skills/MCP 目标、`.agents/skills` 共享根与重启提示。
- **MCP schema 变体 codec（2026-12-24 追加）**：`mcp.rs` 新增 `EntrySchema`（`@gemini`/`@copilot`/`@opencode`/`@windsurf`）：
  - Gemini CLI / Qwen Code：HTTP 写 `httpUrl`、SSE 写 `url`、不写 `type`（`json:mcpServers@gemini`）
  - Copilot CLI：stdio 写 `type: "local"`，远端 `type: "http"|"sse"`（`json:mcpServers@copilot`）
  - OpenCode：`type: "local"` + `command: [cmd,...args]` + `environment` / `type: "remote"` + `url`（`json:mcp@opencode`）；优先 `opencode.jsonc`，读取容忍注释/尾逗号（写回不保留注释）
  - Windsurf：远端写 `serverUrl`（`json:mcpServers@windsurf`）
  - `entry_view()` 统一 discover/import 的字段归一化；`supported_format()` 拒绝未知 schema；JSONC 清洗器带单测/集成测试
- **测试**：新增 `crates/agenthub-core/tests/adapters_catalog.rs`（现 13 项）；`tests/my_ai_stack.rs` 改为按 `all_adapters().len()` 动态断言。
- **文档**：`ADAPTER-SPEC.md` 增加 §2.4 支持等级、§3.6 声明式目录矩阵与 §4 声明式扩展步骤；`AGENT-COMPATIBILITY.md` 增加 §11 声明式扩展证据索引与真机验证流程；README / ARCHITECTURE / PRD / TEST-PLAN 同步 40 个适配器口径。
- **跨 Agent 协作底座（L1–L3，2026-12-24 追加）**：
  - **L1 本地 MCP 端点**：`agenthub mcp serve [--project <dir>]`（stdio JSON-RPC；initialize/ping/tools/list/tools/call），6 个工具：`agenthub_agents`、`agenthub_capabilities`、`agenthub_health`、`agenthub_handoff_read`、`agenthub_handoff_write`、`agenthub_request_change`；只读为主，`request_change` 仅持久化计划（返回 `operationId`/`planHash`，不 approve/apply），每次工具调用写 `collab.tool.call` 审计
  - **引导技能**：`agenthub collab bootstrap --agents ... [--dry-run|--yes]` 把内嵌 `agenthub` SKILL.md 导入中央库并经事务分发（`collab::BOOTSTRAP_SKILL_MD`）
  - **L2 Context Handoff**：`<project>/.agenthub/handoffs/<id>.json|md`；`handoff list/show/new` CLI、`handoff_list/read/write` Tauri 命令与 TS API；项目必须在已登记 project roots 内（`agenthub projects list/add/remove`）；创建/更新写 `collab.handoff.write` 审计
  - **L3 跨 Agent 验证**：SCHEMA_V5 为 `validation_runs` 增加 `verifier_agent_id` / `verifier_agent_version` / `verifier_role`（implemented/reviewed/tested/verified）；`ValidationRun` 暴露 verifier 信息与 `stale`；verifier Agent 升级后证据标 stale，不计入 Verified 且健康原因提示重新验证；`AgentHealth.staleValidationCount`；`skills validate --verifier-agent <key> --role <role>`
  - **测试**：新增 `tests/collab.rs`（8 项）与 `crates/agenthub-cli/tests/collab_cli.rs`（4 项）；迁移/验证测试更新至 SCHEMA_V5
  - **文档**：新增 `docs/COLLAB.md`；README / PRD 边界（本地 MCP 工具端点 ≠ 运行 Agent）/ CLI.md 同步
  - **验证**：新增 `scripts/collab_verify.sh`（隔离端到端验证，15 项 PASS）与 `docs/proposals/COLLAB_VERIFY_2026-12-24.md` 记录（真实 CLI 二进制 + 临时 home；含 MCP stdio 会话、人工审批闭环、verifier provenance 与模拟升级后 stale 降级、register-mcp、并行 handoff 写入、超限消息拒绝）
  - **生产就绪加固（Phase 2–3 审计修复）**：MCP 单条消息上限 1 MiB（超限 `-32600` 且流继续）；handoff 字段/总量上限（goal 4096 字符、单条 2048、每类 200 项、总计 256 KiB）；协议版本协商（仅声明 `2025-06-18`，未知版本降到基线）；MCP 工具对 runtime lock 忙做有界重试（25×40ms）并把 50 路并发 handoff 写入从 10/50 成功提升到 50/50；`collab_audit_tool` 增加锁重试（10×20ms）；handoff Markdown 写失败回滚 JSON；`util::atomic_write` 拒绝覆盖目录（修复目录被移走留下孤儿备份）；新增 `agenthub collab register-mcp --agents ... --yes` 一键定义并分发 AgentHub 自身 MCP 端点；审计报告 `docs/proposals/PRODUCTION_READINESS_COLLAB_2026-12-24.md`

## 0.5.0（生产安全修复切片） — 2026-10-29（随 v0.5.0 tag 一并发布，未单独发版）

> D-3 裁定（2026-11-11，M0-R）：本节修复已包含于 `v0.5.0` tag（`master@b5ef694`；`git log v0.5.0..HEAD` 为空、无 v0.5.1 tag）。故不再补造 0.5.1 Release，本节内容归档至 0.5.0。版本序列修复过程见 `docs/proposals/M0_R_CHANGELOG.md`。

### Fixed

- **runtime.lock 释放竞态**：guard Drop 不再删除 `<data_dir>/runtime.lock`（删除会让"旧 inode 持有者"与"新文件持有者"并存，互斥失效）。回归测试 `tests/runtime_lock.rs::releasing_the_lock_must_not_unlink_the_lock_file`（修复前红/修复后绿）。
- **跨进程互斥覆盖补全**：import、scan-import、settings / library-root 迁移、profile 增删改、MCP 增改导入、校验记录、项目根设置、计划持久化（`persist_plan`）、recover、agent 记录同步全部持有 runtime lock（`runtime_guard`，线程内可重入）；`sync_agents` 改为变化检测——稳态下只读路径不再写库。测试 `tests/safety_fixes.rs`。
- **诊断导出脱敏**：MCP `url` 剥离 query/fragment/userinfo；stdio `args` 中 `--api-key/--token/--secret/--header` 等后随值与内联 `=` 形式替换为 `[REDACTED]`；导出 JSON 全量 `$HOME`→`~` 折叠。新增 `redact.rs`（单元测试）+ 集成测试；`docs/SECURITY.md §3.6` 记录脱敏边界与残余风险（自定义 flag 不识别）。
- **Profile 更新原子化**：先全量校验 capability，再在单事务内替换 items；中途失败保留原 profile（复现测试覆盖）。
- **备份文件权限**：备份目录 0700、DB/manifest 0600（`library.rs::restrict_owner_permissions`），防多用户本机与同步盘默认可读。
- **library-root 迁移失败回滚**：目录拷贝或 `set_setting` 失败时清除新根残留（`validate_new_root` 保证其为空），不再留下孤儿半份拷贝或阻塞重试。
- `scripts/v31_acceptance.sh`：pre-migration backup 断言仅在真实发生 v2→v3 迁移时执行（已 v3 的重跑 SKIP，不再误报 FAIL）。
- **runtime lock 线程内重入计数**：嵌套持锁调用（`import_scan_skills` → `import_skill` 等）的内层 lease 释放不再提前清除持有标记（深度计数），修复同批操作被误判 `runtime is busy` 的缺陷（`tests/scan_adopt.rs` 回归）。

### Security

- `docs/SECURITY.md` 新增 §3.6（诊断导出脱敏边界）、§3.7（备份/恢复能力与残余风险）、§3.8（跨进程互斥范围与已知限制）。

## 0.5.0 — 2026-10-28

### Added

- **跨进程运行时锁**（借鉴 juejin-cn/juejin-usage 的 `tud.pid` 互斥思路，独立实现）：新增 `agenthub-core/src/runtime.rs`；GUI 与 CLI 共用数据，修改类操作（apply / rollback / backup / restore）全程持有 `<data_dir>/runtime.lock`（flock，进程死亡自动释放、无陈旧锁），忙时另一进程得到 `Blocked` 错误并指明持有者（kind + pid）；只读操作不受影响。测试含**真实跨进程竞争**（self-exec 生成独立持有进程）。
- **MCP headers 入 Keychain（0.5.0 安全修复）**：headers 值不再明文入库——DB 行只存 header 名（值置空），值存 `com.agenthub.mcp` Keychain（`server/header/<name>`）；分发计划 payload 剥离 headers，执行时与 env 一同从 Keychain 重建；`list_servers` 自动迁移 0.4 存量明文行；MCP 视图返回掩码值并在缺失时给出 issue。测试 `tests/mcp.rs` 新增 1 个。
- **Keychain 写入不经 argv**：`set_secret` 默认走 `security -i` stdin 模式，secret 不出现在进程参数（含引号/反斜杠/换行的值回退 argv，已在 docs/SECURITY.md R3 声明）。
- **CLI `diagnostics` 诊断导出**：`agenthub diagnostics [FILE]` 输出无 secret 的 JSON 报告（doctor 检查、agent 列表、掩码 MCP、dashboard 统计、技能计数），默认写入 `~/Downloads/agenthub-diagnostics-<ts>.json`。
- **AI 协作仓库工程**（借鉴 juejin-usage 的 AGENTS.md / CONTEXT.md 方法）：新增 `AGENTS.md`（仓库地图 + 硬约束）、`docs/CONTEXT.md`（领域术语表与不变量）、`CONTRIBUTING.md`（分支 / Commit / PR / 工作流规范）。
- **README 安全说明**新增「数据边界（收集 / 不收集清单）」小节。

### Changed

- `docs/ARCHITECTURE.md` 分层表新增「运行时锁」一行（已验证标记）。

## 0.4.0 — 2026-10-20

修复用户反馈「技能库始终只有两个，实际本机不同 Agent 安装的技能很多」。把**扫描发现**做成 Skills 页一等公民，并新增批量采纳（central library import）。

> 产物状态：**0.4.0 `.app`（7.52 MiB）与 `AgentHub_0.4.0_aarch64.dmg`（3.97 MiB）已于 2026-10-20 17:36–17:37 构建**，`/Applications/AgentHub.app` 已覆盖安装 0.4.0。签名/公证未做。

### Added

- **Skills 页「中央库 (N) / 扫描发现 (M)」Tabs**：`/skills?tab=discovered` 深链；扫描发现按 `(slug, contentHash)` 跨 Agent 分组去重，展示 已在库/未入库/只读来源、涉及 Agent、路径、体积；搜索/状态筛选（未入库/已在库/只读）、每页 100 行加载更多；选择与分页独立。
- **批量导入中央库**：新 Tauri 命令 `skills_import_scan`；新 CLI `skills adopt [--agents ...] [--include-read-only] [--max N] [--dry-run] [--yes]`。确认对话框显示数量/体积/目标 Agent/路径，明确「只复制到中央库、不改 Agent 目录」；后端默认跳过只读来源（builtin/marketplace/workspace/connector），按 `(slug, contentHash)` 去重、跳过已在库、失败逐条返回；dry-run 可预览。
- **`DiscoveredSkill.rootSource`**：扫描写入 rootSource 分类（adapter/project/custom/builtin/marketplace/workspace/connector/shared/unknown）。
- **入口**：Dashboard 未入库非只读技能计数卡 + `/skills?tab=discovered`；Agents「查看扫描发现」；Onboarding 扫描步骤显示可导入数量。
- **测试**：`crates/agenthub-core/tests/scan_adopt.rs` 2 个（跨 Agent 去重/只读跳过/dryRun 不写/重复幂等/include-read-only；按 Agent 过滤）；前端 `discovered.spec.ts` 9 个。
- **文档**：README/PRD/ARCHITECTURE/UI-SPEC/ADAPTER-SPEC/TEST-PLAN/ROADMAP/ACCEPTANCE-REPORT 更新采纳工作流。

### Changed

- Skills 页从「只显示已导入中央库」改为「中央库 + 扫描发现」双 Tab 工作流。
- 扫描结果现在携带 `rootSource`；旧 scan payload 缺字段按 `unknown` 处理（`#[serde(default)]`）。
- Tauri 命令数 47 → 48；后端 `ScanImportRequest/ScanImportResult`，审计写 `skills.adopt_scan`。

### Fixed

- **用户反馈：技能库只有两个**：真实机器重新扫描 **396** 候选 → 跳过只读 **273**、重复 **11**、导入 **112**（约 **55 MB**，失败 **0**）→ 中央库 capability **2 → 111**（112 次导入按版本共存形成 111 个 capability）。证据 `/tmp/agenthub-adopt-real/`。
- 批量采纳默认不导入 Agent 内置/市场缓存，避免把无关缓存全部复制进库。

### Known issues

| 严重度 | 问题 | 参考 |
|---|---|---|
| 中 | 未签名/未公证（0.4.0 DMG 已产出并安装） | 本文件版本状态 |
| 中 | 批量采纳只复制文件；不验证运行/依赖/审计（需后续用 Validator/Health） | PRD K / VALIDATION |
| 低 | 只读来源需显式 `--include-read-only`；默认 273 条不导入，可能低于用户预期 | README/CLI help |
| 低 | 同名不同内容会形成多个 capability version；UI 按 slug 展示版本关系 | DATA-MODEL |

### Verification status

- `./scripts/cargo.sh test -p agenthub-core`：**82 passed / 0 failed**（44 unit + 38 integration；新增 scan_adopt 2）。
- `./scripts/cargo.sh test -p agenthub-cli`：**16 passed / 0 failed**；Rust 合计 **98 passed**。
- `pnpm test`：**8 files / 38 tests passed**；`pnpm build` 通过。
- 真实 Mac：396→112/111、55MB、失败 0；证据 `/tmp/agenthub-adopt-real/`。
- 未验证：GUI 手动批量采纳点击流、真实只读来源 include 行为差异、签名/公证。

---

## 0.3.0 — 2026-10-20

新增两个 Agent 适配器（Qwen Work / Doubao Work），适配器总数 **9 → 11**；新增 4 个集成测试与真实 Mac 适配器验收。

> 产物状态：**0.3.0 `.app`（7.50 MiB）与 `AgentHub_0.3.0_aarch64.dmg`（3.96 MiB）已于 2026-10-20 16:47–16:48 构建**，`/Applications/AgentHub.app` 已覆盖安装 0.3.0。签名/公证未做。

### Added

- **Qwen Work（千问工作，`qwen-work` / `builtin.qwen-work`，Alibaba）**：
  - 检测 `/Applications/QwenWorkCN.app`（也支持 Qwen Work.app / QwenWork.app）或 `~/.qwenworkcn`；本机 **VERIFIED**（版本 1.3.1）。
  - 技能根 `~/.qwenworkcn/skills`（本机真实 31 个技能：create-skill/dingtalk-*/pptx/xlsx/pdf/media-*/qwenwork-guidance 等）；无已验证项目级根。
  - 插件目录常量 `~/.qwenworkcn/plugins`、`~/.qwenworkcn/plugins-custom`（目录可不存在；manifest `.codex-plugin/plugin.json`），只读发现。
  - 自定义 MCP `~/.qwenworkcn/mcp.json`（JSON `mcpServers`；stdio command/args/env，HTTP/streamable-http url/type）；路径来自 app.asar 常量 `CUSTOM_MCP_CONFIG_PATH=constants.r("mcp.json")`，写入/移除保真由 `adapters_extended.rs` fixture 验证。
  - symlink/热加载/MCP 真实生效方式 **VR**；无 CLI。
- **Doubao Work（豆包工作，`doubao-work` / `builtin.doubao-work`，ByteDance）**：
  - 检测候选 app 名 + `~/Library/Application Support/Doubao|豆包`、`~/.doubao`；本机 **NOT_INSTALLED**（只有豆包浏览器），存在时状态 **VerificationRequired**。
  - 无已验证全局技能根；workspace 本地 `.user_skills`（社区指南）与 `.doubao/skills`（代码识别）；仅当用户注册 workspace 为 custom root 后可分发，否则 plan **blocked**。
  - MCP/插件 **manual-only**：应用 UI「技能 · 连接器 · 伙伴」新建连接器/由 AI 安装；AgentHub 不写任何本地 MCP/插件文件。
  - symlink/热加载 **VR**；参考官网/社区指南见 `AGENT-COMPATIBILITY.md §3.10`。
- **测试**：新增 `crates/agenthub-core/tests/adapters_extended.rs` 4 个用例（注册表含 11、Qwen 检测/扫描/插件发现、Qwen MCP 写入/移除保真、Doubao workspace 扫描/无根 blocked/注册 custom root 后部署）。
- **真实 Mac 适配器验收**：`agents list` 11 个（Qwen installed / Doubao not_installed）；`skills scan` 396 技能（invalid 5、conflicts 7），Qwen 31 个；`health --agents --record` 新增 Qwen 1.3.1。证据 `/tmp/agenthub-adapters-real/`。
- 文档：AGENT-COMPATIBILITY / ADAPTER-SPEC / README / PRD / ROADMAP / TEST-PLAN 增加 Qwen/Doubao。

### Changed

- 适配器总数 9 → 11；UI Agents 列表自动显示，无需新页面。
- README 支持 Agent 表新增 Qwen Work（本机 VERIFIED）与 Doubao Work（NOT_INSTALLED/VR）。
- 版本 bump 到 **0.3.0**（Cargo.toml/package.json/tauri.conf.json）。

### Fixed

- 本轮无代码缺陷修复；新增测试覆盖两个 adapter 的检测/扫描/MCP/项目根行为。

### Known issues

| 严重度 | 问题 | 参考 |
|---|---|---|
| 中 | Qwen Work：symlink 行为、热加载、`mcp.json` 改动生效方式均 VR；MCP 写入只在 fixture 验证，未改真实配置 | AGENT-COMPATIBILITY §3.9 |
| 中 | Doubao Work 本机未安装；workspace `.user_skills` 仅社区指南；MCP/插件 manual-only；无全局安装根 | AGENT-COMPATIBILITY §3.10 |
| 中 | 未签名/未公证（0.3.0 DMG 已产出并安装） | 本文件版本状态 |
| 低 | Qwen 插件目录本机不存在（代码常量）；Doubao 无版本来源 | ADAPTER-SPEC §3.5 |

### Verification status

- `./scripts/cargo.sh test -p agenthub-core`：**80 passed / 0 failed**（44 unit + 36 integration；含 adapters_extended 4）。
- `./scripts/cargo.sh test -p agenthub-cli`：**16 passed / 0 failed**；Rust 合计 **96 passed**。
- `pnpm test`：**7 files / 29 tests passed**；`pnpm build` 通过。
- 真实 Mac 适配器证据：`/tmp/agenthub-adapters-real/`（agents/scan/agent-health JSON，err 为空）。
- 未验证：Qwen symlink/热加载/MCP 生效方式；Doubao 全部（本机未安装）；签名/公证。

---

## 0.2.0 — 2026-10-20

产品定位升级为 **AgentHub · Capability Control Center**。第二轮落地 **Capability Validation Platform**：DB v2、静态审计、依赖/环境诊断、更新影响、人工验证证据、Agent Health Monitor、CLI/UI 新命令与页面。安装/同步继续复用第一轮事务引擎，不重复实现。

> 版本状态：`Cargo.toml`/`package.json`/`tauri.conf.json` 已 bump 到 **0.2.0**；0.2.0 `.app`（7.49 MiB）与 `AgentHub_0.2.0_aarch64.dmg`（3.95 MiB）已于 16:33–16:34 构建，`/Applications/AgentHub.app` 已覆盖安装 0.2.0。签名/公证未做；旧 0.1.0 DMG 仍在 bundle 目录（可清理，产物以 0.2.0 为准）。

### Added

- **Capability Validator**（`audit.rs`）：确定性静态审计；spec/security/quality/dependency 规则；finding（id/severity/category/title/detail/path/suggestion）、status `pass|warn|fail`、risk `low..critical`；不执行脚本、不联网、无 AI 评分；凭据值脱敏。
- **依赖与环境诊断**（`deps.rs`）：shebang runtime 真实探测（`--version`，2s 超时）、`requirements.txt`/`pyproject.toml`/`package.json` 解析、Python/Node 兼容性提示；MCP/凭据静态 `unknown`；status `healthy|needs_attention|unknown`。
- **更新影响分析**（`impact.rs`）：版本文件 diff（最多 500 条 + 真实总数）、classes（`docs_only`/`skill_md_changed`/`new_script`/`removed_script`/`script_changed`/`new_network_domain`/`removed_network_domain`/`new_dependency`/`removed_dependency`/`new_binary`/`files_added`/`files_removed`/`large_change`）、风险、`requiresRevalidation`；写入 `update_impacts`；分发计划 warnings 显示。
- **人工验证证据**（`validation_runs`）：agent/case/status/notes/evidence/kind；明确「封闭 Agent 无法自动 E2E，这是人工证据不是自动通过」；只有 manual passed 可贡献 verified。
- **健康状态机**（`validation.rs`）：`NotDeployed` / `Failed` / `NeedsAttention` / `Verified` / `Unverified`；安装≠验证；audit fail 或 deps needs_attention 优先；只有当前版本全部安装 Agent manual passed 才 verified；旧版本证据失效。
- **Agent Health Monitor**（`agent_health.rs` + `agent_versions`）：读取 `.app` 的 `CFBundleShortVersionString`（plutil→XML→mdls）与 CLI `--version`；首次 baseline；版本变化提示重新扫描/验证；同秒用 rowid 决胜。
- **DB v2**：新增 `capability_audits`、`dependency_reports`、`update_impacts`、`validation_runs`、`agent_versions`；v1 自动升级、幂等；真实 `~/.agenthub` 已验证。
- **Tauri 命令（47，+9）**：`skills_audit`、`skills_dependencies`、`skills_audit_history`、`skills_preview_update`、`skills_health`、`health_overview`、`validations_list`、`validations_record`、`agent_health`。
- **CLI**：`health`（`--agents`/`--record`）、`skills audit|deps|impact|validate`；audit fail → 退出码 2，deps needs_attention → 2。
- **UI**：`/health` 页（摘要/筛选/搜索/能力表/重新检查）；SkillDetail 四区块（安全审计/依赖与环境/更新影响/验证证据）；Agents 版本健康；Dashboard 健康摘要与 Skills 健康列；分发预览 `UpdateImpactSummary` 与「需重新验证」提示。
- **测试**：core unit 44、integration validator 11；CLI validator 7；前端 health/health-ui 测试；same-second 排序回归。
- 文档：新增 [VALIDATION.md](VALIDATION.md)；更新 README/PRD/ARCHITECTURE/DATA-MODEL/ADAPTER-SPEC/SECURITY/UI-SPEC/TEST-PLAN/ROADMAP；截图 `docs/evidence/gui-health.png`。

### Changed

- 产品定位：能力管理器 → **Capability Control Center**；README/PRD 增加验证工作流「导入 → 审计 → 依赖 → 分发（含影响）→ 验证证据 → 更新 → 回滚」。
- `service.rs` 分发计划在版本更新时自动计算 impact，并把摘要/`requiresRevalidation` 写入 plan warnings。
- `installations.scope` 已记录（global/custom）；`scan_results.scope` 已写入；import 已写 operations + JSONL 审计（第一轮末尾）。
- MCP env 不再进入 `operations.plan`（第一轮末尾修复，0.2 沿用）。
- Agent 版本观测首次为 baseline；版本变化只提示重新扫描/验证，不自动阻断。

### Fixed

- **same-second Agent 版本排序**（QA 发现）：`agent_versions` 读取/列表改为 `detected_at DESC, rowid DESC`；同秒多次写入取最新一条，回归用例已启用。
- **人工 passed 不能覆盖 audit fail**：健康推导安全优先，`manual_pass_cannot_override_a_failed_static_audit` 回归。
- **静态审计密钥泄露风险**：finding/操作/日志不写原值（redacted），`...never_store_raw_secrets` 回归。
- **DB v1→v2**：旧库自动建新表并保留数据（`v2_migration_rebuilds_tables_and_preserves_v1_data`）。
- 第一轮遗留（MCP preflight/CLI dry-run/DMG/安装）保持修复状态。

### Known issues

| 严重度 | 问题 | 参考 |
|---|---|---|
| 中 | 静态审计是启发式规则，可能漏报/误报；不是完备安全证明 | VALIDATION §10 |
| 中 | 人工证据 notes/evidence 是用户输入，不做真实性/防伪证明 | VALIDATION §6 |
| 中 | MCP/凭据依赖仍为静态 `unknown`；未试连/未验证凭据有效性 | SECURITY R15 |
| 中 | Agent 版本探测依赖 app bundle/CLI 输出；非标准打包可能 unknown | ADAPTER-SPEC §3.5 |
| 中 | MCP headers 仍明文；`security -w` argv；快照/备份含配置 | SECURITY R2-R4 |
| 中 | 未签名/未公证（0.2.0 DMG 已产出并安装） | ROADMAP R11 |
| 低 | 项目级安装仍按 custom root 处理；`target_within_roots` 未接入；备份恢复未实现 | ARCHITECTURE §9 |
| 低 | 无 Tauri GUI 自动化（Health/分发点击流）；仅人工截图 | TEST-PLAN §6 |

### Verification status

- 0.2.0 产物：`AgentHub.app`（7.49 MiB）与 `AgentHub_0.2.0_aarch64.dmg`（3.95 MiB）已于 2026-10-20 16:33–16:34 构建；`/Applications/AgentHub.app` 已覆盖安装 0.2.0。签名/公证未做。
- `./scripts/cargo.sh test -p agenthub-core`：**76 passed / 0 failed**（44 unit + 32 integration，validator 11）。
- `./scripts/cargo.sh test -p agenthub-cli`：**16 passed / 0 failed**。
- Rust 合计 **92 passed / 0 failed**；`./scripts/cargo.sh check -p agenthub` exit 0。
- `pnpm test`：**7 files / 29 tests passed**；`pnpm build` 通过。
- 真实 Mac validator：DB v1→v2、Agent 版本、audit/deps/impact/validate；证据 `/tmp/agenthub-validator-real/`。
- GUI（隔离 home）：Dashboard 健康摘要/onboarding/中文界面/活动历史；截图 `docs/evidence/`。
- 未验证：签名/公证、GUI 自动化、真实 Keychain 正向、真实 MCP 配置写入、并发/中断/磁盘满、非 macOS。

---

## 0.1.0 — 2026-10-20

首个可运行版本：本机多 Agent 能力管理核心、CLI、Tauri 命令层、GUI、测试基线与文档。已完成真实 Mac 验收与 GUI 运行验收；MCP 正常路径可用；DMG 已产出，headers 凭据化与签名/公证仍未完成。

### Added

**核心引擎（`agenthub-core`）**

- Agent 适配器框架 `AgentAdapter` + 9 个内置适配器：Codex、ChatGPT、TRAE (International)、TRAE CN、ZCode、WorkBuddy、DeepSeek Harness、Claude Code、Cursor（`adapters/mod.rs`、`adapters/builtin.rs`）。
- 只读扫描：全局/项目/自定义根，`SKILL.md` 解析、内容 hash、`scan_results` 缓存、duplicates/conflicts/invalid 统计（`scan.rs`、`skill.rs`）。
- 技能导入：文件夹、单 `SKILL.md`、zip（路径穿越/symlink/大小/条目数防护）、Git 浅克隆、Agent 目录；内容去重与版本化（`service.rs:614`、`skill.rs:373`、`skill.rs:462`）。
- 中央库：`library/skills/<slug>/<hash12>` 不可变版本、staging、snapshots、backups、logs 目录布局（`library.rs`）。
- 事务化分发：计划（create/replace/noop/conflict/blocked）→ 预检 → 快照 → copy/symlink 写入 → hash 校验 → 记录；失败逆序补偿（`ops.rs:79`）。
- 回滚：基于快照与 `previous_installation`，限制 success/partial、一次性、拒绝覆盖外部修改（`ops.rs:717`）。
- SQLite 持久化：SCHEMA_V1（13 张表）、`PRAGMA user_version` 迁移、WAL/外键/WAL busy timeout（`db.rs:14`、`db.rs:444`）。
- MCP：定义 CRUD、从 Agent 配置只读发现、Keychain env 值、分发/移除计划与写入、多格式 codec（`json:mcpServers`、`json:mcp.servers`、`json:<path>`、`toml:mcp_servers`）（`mcp.rs`）。
- Profiles：4 个内置空预设 + 自定义 CRUD + 应用计划（`service.rs:1702`、`service.rs:1775`）。
- 插件只读发现（Codex/TRAE CN/WorkBuddy）与 `plugin_records` 同步（`service.rs:1628`）。
- 诊断 `doctor()`、Dashboard 聚合、`check_changes()` 漂移/缺失/更新检测、完整备份（VACUUM INTO + manifest）（`service.rs:1371`、`service.rs:1422`、`service.rs:1523`、`library.rs:122`）。
- 安全工具：目录哈希（逃逸 symlink 拒绝）、`symlink_metadata` 删除、原子写、staging + rename、路径规范化（`util.rs`）。

**CLI（`agenthub`）**

- 全局 `--home <dir>`（等价 `AGENTHUB_HOME`）与 `--json`。
- 命令：`doctor`、`agents list`、`skills list|scan|import|install|uninstall|sync|rollback`、`mcp list|discover|distribute`、`operations list`、`profiles list`、`backup create`、`backups list`。
- `skills uninstall <installation-id...>`：按安装 id 卸载，支持 `--dry-run/--yes/--force`。
- 变更门禁：默认只打印计划，`--yes` 才执行；`--dry-run` 只预览；blocked/conflict 返回退出码 2（`agenthub-cli/src/main.rs:531-565`）。
- 退出码：0 成功、1 失败、2 部分成功/需确认。

**Tauri 命令层**

- 38 个命令覆盖 bootstrap/settings/dashboard/doctor/agents/scan/changes/skills/operations/snapshots/backups/MCP/plugins/profiles（`src-tauri/src/lib.rs`）。
- 单例 `AppState`，初始化失败返回可读错误。

**前端基础（`src/`）**

- 设计 token 与组件样式：明暗主题、按钮/输入/卡片/表格/徽章/模态/toast/矩阵/骨架/动效/reduced-motion（`src/styles.css`）。
- i18n：zh/en 全量页面文案（`src/i18n/`），默认 zh。
- Tauri API 类型封装（`src/lib/api.ts`，38 命令）、状态/色调解算（`src/lib/status.ts`）、安全 Markdown 块解析（`src/lib/markdown.ts`，无 `v-html`）。
- Pinia stores：app/ui/skills/operations（主题/语言/toast/dashboard/scan/回滚/备份/doctor/changes）。
- Vite 配置（端口 1420、vitest jsdom、`src/**/*.spec.ts`）。
- 页面/路由/组件：`App.vue`、`main.ts`、`router.ts`、11 个视图（含 Skill 详情、Matrix、Onboarding）与 17 个组件；`pnpm build` 通过。
- 隔离 home 下 GUI 运行验收通过（Dashboard/onboarding/中文界面/活动历史）；截图见 `docs/evidence/`。

**测试**

- `agenthub-core/tests/`：lifecycle、scan_import、distribution、conflict、mcp、security_zip、git_import，共 21 个集成测试。
- `agenthub-cli/tests/cli.rs`：9 个真实进程端到端测试。
- `src/**/*.spec.ts`：5 个前端测试文件 / 21 个测试（status、markdown、format、i18n、app-smoke）。
- 共同 fixture 使用临时 home，不触碰真实 Agent 目录（`tests/common/mod.rs`）。
- 真实 Mac 验收脚本 `scripts/real-acceptance.sh`（唯一 slug、目标不存在才执行、失败清理）。

**文档**

- 新增 `README.md`、`docs/PRD.md`、`ARCHITECTURE.md`、`DATA-MODEL.md`、`ADAPTER-SPEC.md`、`SECURITY.md`、`UI-SPEC.md`、`TEST-PLAN.md`、`ROADMAP.md`、`CHANGELOG.md`、`ACCEPTANCE-REPORT.md`。
- 交叉链接现有研究：`REFERENCE-STUDY.md`、`AGENT-COMPATIBILITY.md`、`compat-evidence/`。

### Changed

- 扫描冲突语义：从「同 hash 跨 Agent 计 conflict」改为「同 slug 不同 hash 计 conflict；同内容跨 Agent 计 duplicate（正常分发）」（`scan.rs:202-226`）。
- TRAE CN 扫描根补齐 peer 目录 `.trae/skills` 与共享根 `.agents/skills`；新增全局 MCP 目标 `~/Library/Application Support/Trae CN/User/mcp.json`（`builtin.rs:373-435`）。
- Codex 扫描根补充 `.agents/skills`；安装根仍为 `~/.codex/skills`（`builtin.rs:127-137`）。
- DSH `symlink_support` 从 `Unverified` 改为 `Supported`（本机证据；`builtin.rs:725-729`）。
- MCP 写回：`write_entries` 会清理不在目标列表中的 stale key（JSON `retain`、TOML `table.remove`），`remove_entry` 真正生效（`mcp.rs:203-300`）。
- MCP 执行路径接通：`Executor::apply` 的 kind 白名单加入 `McpDistribute`/`McpRemove`，`apply_item` 允许 `mcp_config`（`ops.rs:80-90`、`ops.rs:314-320`）。
- 预检/执行对 blocked 项改为「跳过并记录 skipped」，整体 `partial`（`ops.rs:113-132`、`ops.rs:200-292`）；CLI 仍在门禁处拒绝含 blocked 的计划。
- CLI 从 3 行占位升级为完整薄前端（约 1324 行），与 GUI 共享同一个 `AgentHub`；新增 `skills uninstall`。
- MCP 计划 payload 剥离 env 值（`mcp.rs:883-890`），执行时从 Keychain 重建完整 entry（`mcp.rs:1111-1122`）；`operations.plan` 不再含 env 明文。
- `installations.scope` 记录规划 scope（global/custom；项目根按 custom 处理），`scan_results.scope` 写入 global/project/custom。
- 导入成功后写入 `kind=import` 的 `operations` 行，并追加审计日志。
- 新增 `<library>/logs/operations.log` JSONL 审计：`operation.start/finish/failed` 与 `import`（不记录 secret）。
- Tauri 38 命令新增/变化字段：`AgentView.customSkillRoots`、`McpServerView.headers`，UI 已使用。
- release `AgentHub.app`（7.14 MiB）与 `AgentHub_0.1.0_aarch64.dmg`（3.77 MiB，2026-10-20 15:59）构建通过；`/Applications/AgentHub.app` 已用该构建覆盖安装（0.1.0，`com.agenthub.desktop`）。首次 DMG 尝试因沙箱 hdiutil 权限失败，完整权限重跑成功。

### Fixed

- MCP 移除此前只 upsert、不删除条目（no-op）：`write_entries` 现清理 stale key，临时 harness 与集成测试均验证 TOML/JSON 删除生效。
- MCP preflight 对 `mcp_config` 改为按条目 hash 比较，并在移除计划中记录当前条目 hash；已有配置文件不再需要 `--force`（回归测试通过）。
- CLI `gate_plan` 先处理 `--dry-run` 再判断 `--yes`；`--dry-run` 现在按计划内容返回 0/2。
- 前端补齐 `SettingsView.vue` 后 `pnpm build` 通过（`vue-tsc --noEmit` + Vite）。
- MCP 分发/移除此前被 `OperationKind` 白名单与 `install_kind` 双重拒绝：现已接通。
- `scan_results` 刷新语义、同内容跨 Agent 误报 conflict 的问题；`scan_results.scope` 现在写入。
- 导入/扫描审计空白：导入写 operations；操作生命周期写 JSONL 审计。
- zip 绝对路径/UNC/盘符条目现在在 `safe_relative_path` 直接拒绝。
- DSH symlink 能力声明与本机证据不一致。
- 原子写失败时的回滚路径（临时文件/备份文件清理）与 symlink 删除不跟随链接。

### Known issues（0.1.0 历史；其中 env plan/log/import/GUI 等已在 0.2.0 修复，当前以 0.2.0 为准）

| 严重度 | 问题 | 参考 |
|---|---|---|
| 中 | CLI `--dry-run` 的退出码语义已修复，但「同时给 `--dry-run` 与 `--yes`」的行为仍需在帮助文档中说明 | `agenthub-cli/src/main.rs:538-546` |
| 高 | MCP headers 明文入库并写入配置 | SECURITY R2 |
| 中 | `security` CLI 的 `-w <value>` 会让 secret 短暂出现在进程 argv | SECURITY R3 |
| 中 | 快照/备份包含 Agent 配置副本，可能含 token；未加密 | SECURITY R4 |
| 中 | `target_within_roots()` 未接入 preflight | SECURITY R6 |
| 中 | `VerificationRequired`（Claude Code/Cursor）仍允许安装 | PRD E / SECURITY R7 |
| 中 | GUI 已人工运行验收，但无自动化 GUI 回归 | UI-SPEC §10、TEST-PLAN §6 |
| 中 | 扫描仍不写 operations（只刷新 scan_results） | DATA-MODEL §8 |
| 中 | 项目级安装仍按 custom root 处理，无独立 project scope 流程 | ARCHITECTURE §9 |
| 低 | 完整备份无恢复路径 | ROADMAP Phase 3 |
| 低 | MCP 删除后 TOML 留空 `[mcp_servers]` 表、JSON 留空对象 | ADAPTER-SPEC §8 |
| 低 | Codex 项目级根、Trae CN 项目根、ZCode 远程传输、WorkBuddy `staticHeaders` 仍未验证 | ADAPTER-SPEC §7 |
| 中 | DMG 已产出，但未签名/未公证 | ROADMAP R11、ACCEPTANCE-REPORT |
| 低 | `doctor().home` 实际返回 data_dir（历史命名） | DATA-MODEL / ACCEPTANCE-REPORT |

### Verification status（第一轮基线，历史；当前见 0.2.0）

- `./scripts/cargo.sh test -p agenthub-core -p agenthub-cli`：**exit 0**；core 21 + CLI 9（共 30）全部通过。
- `pnpm test`（vitest）：**5 文件 / 21 测试全部通过**。
- `pnpm build`：**通过**（`vue-tsc --noEmit` + Vite build）。
- 完整 `pnpm tauri build`：**通过**；产出 `AgentHub.app`（7.14 MiB）与 `AgentHub_0.1.0_aarch64.dmg`（3.77 MiB，15:59）；`/Applications/AgentHub.app` 已覆盖安装。首次 DMG 尝试沙箱 hdiutil 失败，完整权限重跑成功。
- **真实 Mac 验收**：导入 → 双 Agent copy 分发 → 扫描 inSync → v2 更新 → 回滚精确 v1 → 卸载（库保留 2 版本）→ backup/doctor 全通过；见 [ACCEPTANCE-REPORT.md](ACCEPTANCE-REPORT.md)。
- **GUI 验收**：隔离 home 下 Dashboard/onboarding 正常（截图 `docs/evidence/`）。
- 本文档中的「已验证」仅指本次真实执行/测试/验收；未验证项见状态标记说明。

## 状态标记说明

- **已验证**：代码路径 + 真实命令/测试输出（core 82、CLI 16、前端 38、`pnpm build`、完整 `pnpm tauri build`、第一轮真实 Mac 安装验收、第二轮 validator、第三轮 adapter、0.4 批量采纳 396→112/111、GUI）。
- **未验证**：签名/公证（DMG 已产出）、GUI 自动化、真实 Keychain 正向、真实 MCP 配置写入、并发/中断、非 macOS、部分 adapter 路径。
- **已知限制**：见上文 Known issues（静态审计启发式、人工证据用户输入、headers 明文、secret argv、备份/快照含凭据、备份恢复、项目 scope、签名/公证等）。
