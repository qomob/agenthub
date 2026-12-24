# AGENTS.md — AI 协作仓库地图

> 本文件是给 AI 编码助手（Claude Code、Codex、Cursor、TRAE、DSH 等）看的**仓库导览与硬约束**。人类贡献者请读 [CONTRIBUTING.md](./CONTRIBUTING.md)；领域概念请读 [docs/CONTEXT.md](./docs/CONTEXT.md)。
> 方法借鉴自 juejin-cn/juejin-usage 的做法：把 onboarding 知识显式写成 AI 可读的契约，而不是留在散落的 commit 历史里。

## 仓库一页图

| 路径 | 职责 | 绝不做什么 |
|---|---|---|
| `crates/agenthub-core` | 唯一业务引擎：能力注册表（SQLite）、适配器、事务化分发、验证平台 | 不含 UI / Tauri 代码 |
| `crates/agenthub-cli` | `agenthub` CLI，薄前端，与 GUI 共用同一个 `AgentHub` 服务 | 不绕过 `service.rs` 直接写 Agent 目录 |
| `src-tauri/src/lib.rs` | Tauri 命令层（73 个 `#[tauri::command]`，目录见 `docs/contract/COMMAND-CATALOG.md`），只做参数转换 | 不含业务规则 |
| `src/**` | Vue 3 前端（14 个页面视图，Pinia + vue-i18n） | 不直接调用 Rust，一律走命令层契约 |
| `skills/agenthub/` | 仓库自带的 agenthub 协作技能（`SKILL.md` + `references/`），由 `collab.rs` 嵌入 | 不作为第三方 skill 来源或被随意改名 |
| `docs/**` | PRD / 架构 / 数据模型 / 验证证据，以代码为准维护 | 不写未实现的「已验证」结论 |
| `skillforge/`、`xskill-are/`、`AgentHub-v3.1/` | 参考资料与历史归档 | 不作为运行时依赖引用 |

## 硬约束（违反 = PR 必须改）

1. **写入只走事务**：对真实 Agent 目录的一切写入只能经 `ops.rs` 的 Executor（plan → preflight → snapshot → apply → verify → record）。`adapters/` 只描述「在哪、支持什么」。
2. **单引擎双前端**：GUI 与 CLI 必须行为一致。改 `service.rs` 时检查 CLI 命令与 Tauri 命令两边是否都需要同步。
3. **错误走统一契约**：新错误优先复用 `error.rs` 既有变体；对外 JSON 用 `contract.rs` 的 `ApiResult<T>` 信封（v3.1）。
4. **跨进程互斥**：新的**修改类**操作（写库 / 写 Agent 目录）必须持有 `runtime.rs` 的 runtime lock；只读操作禁止加锁。
5. **本地优先**：不新增任何网络出站（唯一例外是用户显式触发的 `git clone`）、不新增遥测、不收集 prompt / API Key。

## First Class Citizens（每次改动必查）

- **单引擎双前端**：改了 `service.rs` 的行为 → CLI 与 Tauri 两侧都要有入口/字段；公开命令面变化要重生成 `docs/contract/COMMAND-CATALOG.md`。
- **能力诚实**：adapter / 验证结论没有实测证据就标 `Unverified` / `VerificationRequired`，不猜成 Supported。
- **可逆与留痕**：任何外部写入先快照、可回滚/恢复、写审计；外部改动永不静默覆盖（CAS）。
- **角色默认收窄**：审批/apply 入口必须显式传 `CallerRole`（CLI=`Cli`，Tauri=`Gui`）；`Mcp`/`Remote` 默认拒绝，不添加旁路。
- **平台与隔离**：路径用 `PathBuf` 拼接；测试用 `AGENTHUB_HOME` 隔离；需要桌面验证时不要把「抢占用户前台焦点」当作前提。
- **目录规则**：改 `crates/agenthub-core/src`、`src/adapters`、`crates/agenthub-cli`、`src-tauri` 前先读各自目录的 `AGENTS.md`。

## 常用命令

```bash
pnpm install                        # 前端依赖
pnpm test                           # 前端 vitest
pnpm build                          # vue-tsc + vite build
./scripts/cargo.sh test -p agenthub-core            # 核心引擎测试
./scripts/cargo.sh test -p agenthub-core --test surface_contract   # 边界/命令面守卫
UPDATE_CONTRACT_CATALOG=1 ./scripts/cargo.sh test -p agenthub-core --test surface_contract  # 改命令面后重生成目录
./scripts/cargo.sh build -p agenthub-cli            # CLI
pnpm sidecar                        # 构建 CLI 并暂存为 Tauri sidecar（src-tauri/binaries/agenthub-cli-<triple>）
./scripts/cargo.sh check -p agenthub                # Tauri 命令层检查（externalBin 需要先 pnpm sidecar）
./scripts/cargo.sh clippy --workspace --all-targets -- -D warnings   # 告警即错误（CI 门禁）
python3 scripts/osv_audit.py        # 依赖漏洞审计（OSV API，CI 门禁）
python3 scripts/gen_licenses.py     # 重新生成 docs/THIRD_PARTY_*.txt
pnpm tauri build                    # 完整桌面构建（自动 pnpm build && pnpm sidecar）
```

> 本机若 `rustc` 解析到 Homebrew 1.87（过旧），用仓库的 `./scripts/cargo.sh`（或 `PATH="$HOME/.cargo/bin:$PATH"`）构建。

## 开发工作流约定

- **spec → plan → 实现**：跨模块改动先在 PR 描述或 `docs/handoffs/` 写设计要点与计划，再动代码。
- **测试即验收**：每个行为改动附带 Rust 测试（core）或 vitest（前端）；修复 bug 时先写复现测试。
- **文档随代码走**：`docs/ARCHITECTURE.md` 标注「已验证 / 未验证 / 未实现」，改动落地后更新对应结论，禁止超前宣称；改公开命令面/审批面时同步 `docs/contract/COMMAND-CATALOG.md`（由 `surface_contract` 测试生成，不手改）与 `docs/SECURITY.md`。
- Commit 用 Conventional Commits（`feat(core): ...`），scope 取 `core|cli|gui|docs|adapters`。
