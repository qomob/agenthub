# Orca 思路借鉴：三片垂直切片（设计要点与计划）

- 日期：2026-12-25
- 来源：对照 `stablyai/orca`（MIT，Electron ADE，约 21 万 star）的公开架构与仓库规范，**只吸收模式，不复制任何代码/文案/素材**；本文全部改动为本仓库独立实现。
- 范围：只做「值得学 + 对 AgentHub 有用」的三件，不追 Orca 的产品面（编辑器/终端/浏览器/worktree/mobile/云中继/插件市场）。

## 决策记录

### 切片 A — 文档即导航

1. `docs/ARCHITECTURE.md` 新增：
   - **§8.4 变更路由表（Where does X go?）**：按「你要改什么 → 去哪个文件 → 必须同步什么」列路由，替代散落在各文档里的隐性知识。
   - **§8.5 一条 dispatch 的端到端轨迹**：`plan_install → plan_hash → approve(CallerRole) → apply → preflight → snapshot → apply_item → verify → journal → audit`，引用真实文件和函数。
2. 目录级 `AGENTS.md`（只写该目录最容易破坏的契约，不重复根 AGENTS）：
   - `crates/agenthub-core/src/AGENTS.md`
   - `crates/agenthub-core/src/adapters/AGENTS.md`
   - `crates/agenthub-cli/AGENTS.md`
   - `src-tauri/AGENTS.md`
3. 根 `AGENTS.md` 增补「First Class Citizens（每次改动必查）」与自动守卫命令。

### 切片 B — 契约防漂移 + 审批调用者角色

1. **边界/契约守卫**（`crates/agenthub-core/tests/surface_contract.rs`，纯 std 解析，无新依赖）：
   - `agenthub-core` 的 `Cargo.toml` 不得出现 `tauri*` / HTTP 客户端（`reqwest`/`hyper`/`ureq`/`curl`/`isahc`/`surf`）；`src/` 不得出现 `tauri::`、`use tauri`。
   - `src-tauri/src/lib.rs`：`#[tauri::command]` 定义集合 ↔ `tauri::generate_handler![...]` 注册集合必须 1:1；每个命令函数体必须调用 `state.run*`（薄命令层，无业务逻辑）。
   - **生成式命令目录** `docs/contract/COMMAND-CATALOG.md`：由测试从 `src-tauri/src/lib.rs` 与 `crates/agenthub-cli/src/main.rs` 的 enum 生成并逐字比对；不一致即失败。重新生成：
     `UPDATE_CONTRACT_CATALOG=1 ./scripts/cargo.sh test -p agenthub-core --test surface_contract`。
2. **审批调用者角色（`CallerRole`，默认收窄）**：
   - `model.rs` 新增 `CallerRole { Local, Cli, Gui, Mcp, Remote }`；`is_trusted_local()` 仅 Local/Cli/Gui 为真；`actor_label()` 用于 `approved_by`/审计（`local-user`、`local-user(cli)`、`local-user(gui)`）。
   - `service.rs` 新增 `approve_operation_as(role, …)` 与 `apply_operation_approved_as(role, …)`；非可信角色在进入任何状态读写之前返回 `Error::Blocked`（→ `PERMISSION_DENIED`）。既有 `approve_operation` / `apply_operation_approved` 保留为 `Local`（兼容测试/内部调用）。
   - `ApprovalGrant` 增加 `caller_role`（camelCase `callerRole`）；`OperationView` 增加 `approved_by`（`approvedBy`）；`operation.approved` 审计事件带 `callerRole`。
   - CLI：`approve`/`apply` 传 `CallerRole::Cli`，`operations preview` 打印 `approved by`；Tauri：`operations_approve`/`operations_apply_approved` 传 `CallerRole::Gui`。前端 `src/lib/types.ts` 同步可选字段。
   - 说明：`approved_by` 复用既有列（存 `local-user(cli|gui)` 标签），不新增 schema 迁移；角色枚举在 grant/审计里是结构化值。
3. 顺手修正：`collab.rs` 的 `nextSteps` 里审批命令提示 `--hash` → 实际 CLI 参数 `--plan-hash`（不然 Agent 拿到的下一步跑不通）。

### 切片 C — 自带 skill + 安全文档分级

1. **仓库自带 `skills/agenthub/`**（唯一来源）：
   - `skills/agenthub/SKILL.md`（frontmatter + 规则 + MCP 工具 + CLI fallback，保持短）；
   - `skills/agenthub/references/cli.md`（命令速查 / 退出码 / 审批链）；
   - `skills/agenthub/references/change-flow.md`（plan → approve → apply → recover 与「不得自批」）。
   - `collab.rs` 用 `include_str!` 嵌入这三个文件，删除手写内联 const（避免双源漂移）；`ensure_bootstrap_skill` 一并物化 `references/`；版本 1.0.2 → 1.1.0。
2. **`docs/SECURITY.md` 控制强度分级**（新增 §0.1，诚实边界）：
   - 表 A 确定性执行（代码强制，可回归测试）：preflight/CAS、plan_hash、一次性 token+TTL、`CallerRole` 默认拒绝、runtime lock、快照/回滚/恢复、Keychain-only secret 引用与计划剥离、zip 边界、审计/诊断脱敏、验证层不执行脚本不联网。
   - 表 B 依赖环境/未验证（代码存在但标 Unverified/未实测）：symlink 支持、Keychain 正向写入、MCP 回读、GUI XSS 自动化、非 macOS、签名/公证。
   - 表 C 仅提示/约定（不是安全保证）：SKILL.md 是提示词、静态审计启发式、人工证据为用户输入、UI 文案警示。
   - 明确**非目标**：不沙箱、不提权、不防同用户恶意进程、不防 Agent 绕过 AgentHub 直接改文件、快照/备份不加密。
   - 新增「撤销与恢复入口」表（rollback / recover / backup restore / secret 删除 / 未知撤销项如实列缺口）。
3. 同步文档：`docs/CLI.md`（审批角色/`--plan-hash`）、`docs/COLLAB.md`（skill 文件位置与引用）。

## 非目标

- 不新增网络出站、不新增依赖（守卫测试仅用 std + 已有 dev-dep）、不改前端行为。
- 不改变本地审批的默认可用性（Local/Cli/Gui 仍可审批）；只把「非本地角色」变成默认拒绝并让角色可审计。
- 不照搬 Orca 的代码结构或产品范围。

## 验证计划

```bash
./scripts/cargo.sh test -p agenthub-core --test surface_contract
./scripts/cargo.sh test -p agenthub-core --test v31_operations
./scripts/cargo.sh test -p agenthub-core --test collab
./scripts/cargo.sh test -p agenthub-core --test runtime_lock
./scripts/cargo.sh test -p agenthub-cli --test v31_contract
./scripts/cargo.sh test -p agenthub-cli --test collab_cli
./scripts/cargo.sh test -p agenthub-core
./scripts/cargo.sh test -p agenthub-cli
./scripts/cargo.sh check -p agenthub
pnpm test
pnpm typecheck
```

结果记录见文末「验证记录」。

## 验证记录（2026-12-25）

| 命令 | 结果 |
|---|---|
| `./scripts/cargo.sh test -p agenthub-core --test surface_contract` | 3 passed（首次以 `UPDATE_CONTRACT_CATALOG=1` 生成 `docs/contract/COMMAND-CATALOG.md`：73 Tauri 命令 + 52 CLI 命令；随后逐字比对通过） |
| `./scripts/cargo.sh test -p agenthub-core --test v31_operations` | 14 passed（含新增 2 项：`caller_roles_gate_approval_and_apply_and_are_audited`、`gui_and_local_approval_labels_are_distinct`） |
| `./scripts/cargo.sh test -p agenthub-core --test collab` | 18 passed（bootstrap 部署 `references/cli.md` 与 `references/change-flow.md`；`request_change` 的 nextSteps 断言 `--plan-hash`） |
| `./scripts/cargo.sh test -p agenthub-cli --test v31_contract` | 6 passed（断言 CLI 审批 `callerRole == "cli"`） |
| `./scripts/cargo.sh test -p agenthub-core -p agenthub-cli` | 29 套件，255 passed，0 failed |
| `./scripts/cargo.sh check -p agenthub` | 通过（Tauri 命令层） |
| `pnpm typecheck` | 通过 |
| `pnpm test` | 16 文件，100 passed |

## 实现偏差 / 备注

- **未新增 schema 迁移**：`CallerRole` 的 actor 标签复用既有 `operations.approved_by` 列（`local-user(cli|gui)`）；结构化角色在 `ApprovalGrant.callerRole` 与审计事件 JSON 中。
- **新增审计事件**：`operation.apply`（记录 apply 角色）；`operation.approved` 增加 `callerRole` / `approvedBy` 字段。
- **技能仓库化**：`skills/agenthub/SKILL.md`（1.1.0）+ `references/cli.md` + `references/change-flow.md`，由 `collab.rs` 的 `include_str!` 嵌入（删除内联副本）；`ensure_bootstrap_skill` 一并物化 `references/`。复核时收紧了 SKILL 中关于 token 的措辞（token 只属于用户；Agent 不得索取/接受/使用）。
- **文档**：`docs/SECURITY.md` 新增 §0.1（表 A 确定性执行 / 表 B 环境依赖未验证 / 表 C 仅提示约定 / 非目标）+ CallerRole + 撤销与恢复入口；`docs/CLI.md` 新增 v3.1 审批链；`docs/COLLAB.md` 更新引导技能来源说明；`docs/CHANGELOG.md` 追加 Unreleased 条目。
- 未提交 git（等待用户指示）。

