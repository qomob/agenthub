<div align="center">

<img src="assets/logo.svg" alt="AgentHub" width="72">

# AgentHub · Capability Control Center

**本机 Agent 能力控制中心** — 集中登记散落在各 AI Agent 目录里的 Skills / MCP / 插件，事务化分发、快照回滚、验证留痕；同一引擎以 CLI JSON / Rust crate / MCP 开放给其他工具。

`macOS 11+ · Apple Silicon` · [下载安装包](https://github.com/qomob/agenthub/releases/latest) · License: [MIT](LICENSE)

</div>

---

AgentHub 是**本地优先**的 macOS 桌面应用（Tauri 2 + Vue 3 + Rust + SQLite）：无账号、无云端、无遥测。GUI 与 CLI（56 个命令）共用同一个 `agenthub-core` 引擎，行为一致；其他工具也可通过 **Engine API v1** 复用同一套事务能力。

## 界面截图

| 仪表盘 | Onboarding（隐私与文件访问） | 健康验证 |
|---|---|---|
| ![仪表盘](docs/evidence/gui-dashboard-app-only.png) | ![Onboarding](docs/evidence/gui-onboarding-app-only.png) | ![健康验证](docs/evidence/gui-health-app-only.png) |

## 它解决什么问题

Skills 和 MCP 配置散落在 `~/.codex`、`~/.trae`、`~/.workbuddy` 等各自的目录里，格式互不相同，装没装、装了哪个版本、更新会不会弄坏现有环境，全靠人记。AgentHub 把这些变成一张可审计、可回退的清单：

- **扫描发现**：只读扫描所有已登记 Agent 的技能根与 MCP 配置，跨 Agent 按 `(slug, 内容哈希)` 去重
- **中央库**：一份不可变版本（`library/skills/<slug>/<hash12>`），Agent 目录只是部署副本
- **事务化分发**：计划 → 预检 → 快照 → 写入 → 校验 → 日志；失败自动逆序补偿，按持久 journal 恢复，支持操作级回滚
- **两步审批**：对真实 Agent 目录的写入需要 `planHash` 绑定的一次性 approval token（15 分钟过期）；目标被外部修改时 CAS 拒绝、不覆盖
- **验证留痕**：静态审计 + 依赖诊断 + 更新影响分析 + 人工验证证据 + 健康状态机；「安装 ≠ 可用 ≠ 已验证」
- **跨进程互斥**：GUI 与 CLI 并发修改共享数据库 / Agent 目录时通过 runtime lock 串行化，锁随进程崩溃自动释放
- **凭据与隐私**：MCP env / header 值只存 macOS Keychain 且不进入计划；诊断导出自动脱敏 URL query、argv 秘密与主目录路径
- **跨 Agent 协作（L1–L3）**：本地 MCP 工具端点、文件化 Context Handoff、跨 Agent 验证 provenance 与过期证据检测
- **Engine API v1**：external manager / IDE 插件 / 脚本可复用同一引擎完成「生成计划 → 绑定审批 → 应用 → 回滚/恢复」，无需自己实现 CAS、锁与快照

> **不是**：Skill 市场、Agent 运行时、云同步 / 多设备同步、自动安全认证服务。定位与非目标见 [docs/PRD.md](docs/PRD.md) 与 [docs/SECURITY.md](docs/SECURITY.md)。

## 外部工具集成（Engine API v1）

外部工具接入 AgentHub 有三种形态，共用同一套「只生成计划 → 人批准 → 一次性 token → apply → rollback/recover」生命周期：

| 形态 | 面向 | 入口 |
|---|---|---|
| **CLI JSON**（跨语言首选） | 任何语言的外部工具（Tauri / Electron / Go / Python / 脚本） | `agenthub --json engine ...` + `agenthub --json operations ...` |
| **Rust crate** | Rust / Tauri 工具直接嵌入 | `agenthub-core` 的 `AgentHub::engine_*` 与审批 API |
| **MCP stdio** | Agent 在任务中调用 | `agenthub mcp serve`（只读为主，变更只生成待批准计划） |

```bash
agenthub --json engine info                         # 契约版本 / schema / 审批策略 / 操作目录 / 适配器摘要
agenthub --json engine request-skill --path <skill> --agents codex,workbuddy
agenthub --json operations preview <operation-id>   # 给人看目标、动作、planHash、warning
agenthub --json operations approve <operation-id> --plan-hash <hash>
agenthub --json operations apply <operation-id> --token <one-time-token> --idempotency-key <key>
agenthub --json engine rollback <operation-id>      # 或 `last`
```

- `engine request-*` 只导入 / 写库并生成**待审批计划**，**不写 Agent 目录**；写入仍必须经 `planHash` 审批 + 一次性 token。
- 统一 `ApiResult` 信封（`{ok, data|error, requestId}`）与稳定退出码：`0` 成功、`2` partial、`3` 无效输入 / 不支持、`4` 需要审批 / 计划过期、`5` 运行时失败 / 需人工恢复；失败只写 stderr。
- `Mcp` / `Remote` 调用者默认拒绝审批与 apply；外部工具不得绕过引擎直接写 Agent 目录。
- 已知边界：`engine request-mcp` 仅支持已有 MCP 定义（定义创建与凭据设置需 GUI 或 crate 的 `mcp_upsert` + `mcp_set_secret`）。

完整契约、Rust 嵌入示例、安全边界与版本策略见 **[docs/INTEGRATION.md](docs/INTEGRATION.md)**。

## 跨 Agent 协作底座（L1–L3）

- **L1 本地 MCP 端点**：`agenthub mcp serve` 暴露 6 个工具（agents / capabilities / health / handoff read/write / request_change）；只读为主，`request_change` 只生成计划（`operationId` + `planHash`），必须由人批准，每次工具调用写审计
- **L2 Context Handoff**：`<project>/.agenthub/handoffs/<id>.json|md`，交接单包含 goal / status / from_agent / to_agent / topic / parent_id / done / changed_files / decisions / open_questions / next_steps / verification；`topic` + `parent_id` 把交接串成任务线，列表可按 status/from/to/topic/query/limit 过滤，写入返回 `similarHandoffs` 去重提示；项目必须是已登记 project root
- **L3 跨 Agent 验证**：`validation_runs` 记录 verifier agent + 版本 + 角色（implemented / reviewed / tested / verified）；verifier Agent 升级后证据自动标 `stale`，不计入已通过并由健康结论提示重新验证
- **引导技能 + 自身端点注册**：`agenthub collab bootstrap --agents codex,zcode --yes` 分发引导技能；`agenthub collab register-mcp --agents codex,zcode --yes` 把 AgentHub 本地 MCP 端点（`<binary> mcp serve`）写入目标 Agent 的 MCP 配置

详见 [docs/COLLAB.md](docs/COLLAB.md)。

## 支持的 Agent（40 个内置适配器）

**已在本机实证（11）**：Codex · ChatGPT · TRAE (International) · TRAE CN · ZCode · WorkBuddy · DeepSeek Harness · Claude Code · Cursor · Qwen Work · Doubao Work

**声明式目录（29，基于上游文档与同类工具清单；真机验证前状态为 `VerificationRequired`，支持等级最高 L3）**：

- P0：Gemini CLI · OpenCode · GitHub Copilot CLI · Cline · Goose · Crush · Kimi Code · MiniMax Code · CodeBuddy CLI · Qoder CLI · Qoder CN · Qwen Code · iFlow CLI
- P1：Antigravity · Grok Build · Pi · Oh My Pi · Hermes Agent · OpenClaw · Windsurf · Kiro CLI · Droid · Amp · OpenHands · Warp · Kilo Code · Roo Code · Continue
- P2：Shared Agent Skills (`.agents`) 通用共享根

每个适配器在 `AgentView.supportLevel` 声明能力等级：**L0** 检测 · **L1** 扫描 · **L2** 技能部署 · **L3** MCP · **L4** 真机验证。未验证的能力显式标 `Unverified` / `VerificationRequired`，不做假装集成；`agenthub engine info` 会回报 `l4Verified` / `verificationRequired` 摘要。详见 [docs/ADAPTER-SPEC.md](docs/ADAPTER-SPEC.md) 与 [docs/AGENT-COMPATIBILITY.md](docs/AGENT-COMPATIBILITY.md)。

## 安装

从 [Releases](https://github.com/qomob/agenthub/releases/latest) 下载 `AgentHub_0.6.0_aarch64.dmg`，打开后把 **AgentHub.app** 拖入 `Applications`。

> 当前构建**未做 Apple 签名与公证**（P0 遗留），首次打开 Gatekeeper 会提示无法验证：在 Finder 中**右键 AgentHub.app → 打开**，或执行 `xattr -cr /Applications/AgentHub.app`。公开分发前必须完成 Developer ID 签名 + notarization，见 [docs/SECURITY.md](docs/SECURITY.md)。

**应用自带 CLI**：安装后的包内包含 `agenthub-cli`（`/Applications/AgentHub.app/Contents/MacOS/agenthub-cli`），提供全部 56 个 CLI 命令（`engine`、`operations preview/approve/apply/recover`、`skills`、`mcp`、`collab`、`handoff`、`projects` 等），无需安装 Rust 工具链。可链接到 PATH：

```bash
ln -s /Applications/AgentHub.app/Contents/MacOS/agenthub-cli ~/bin/agenthub   # 确保 ~/bin 在 PATH 中
```

校验完整性：

```bash
shasum -a 256 AgentHub_0.6.0_aarch64.dmg
```

## CLI 快速上手

```bash
# 已安装 DMG 的用户直接使用 ~/bin/agenthub（见上）；从源码构建：
./scripts/cargo.sh build -p agenthub-cli
BIN=./target/debug/agenthub

# 诊断 / 盘点 / 扫描（只读）
$BIN doctor              # 本机诊断（库、数据库、Agent 检测）
$BIN agents list         # 已登记 Agent 与安装状态
$BIN skills scan         # 只读扫描所有 Agent 技能根

# 传统快捷命令：先打印计划，加 --yes 才写入
$BIN skills import --path <目录|zip|SKILL.md>
$BIN skills install <skill-id> --agents codex
$BIN backup create       # 元数据库备份（不含库内容 / Keychain / Agent 配置）

# 外部工具 / 两步审批（Engine API v1；写入必须经审批，推荐给自动化与外部工具）
$BIN --json engine info
$BIN --json engine request-skill --path <目录|zip|SKILL.md> --agents codex,workbuddy
$BIN --json operations preview <operation-id>
$BIN --json operations approve <operation-id> --plan-hash <planHash>
$BIN --json operations apply <operation-id> --token <token> [--idempotency-key <key>]
$BIN --json engine rollback <operation-id|last>
$BIN --json operations recover <operation-id>   # 失败 / partial 后按 journal 续作或补偿

# 跨 Agent 协作底座（L1–L3）
$BIN projects add <项目目录>                        # 登记项目根（handoff / 项目级扫描）
$BIN collab bootstrap --agents codex,zcode --yes    # 给 Agent 安装 AgentHub 引导技能
$BIN collab register-mcp --agents codex,zcode --yes  # 把 AgentHub MCP 端点注册进 Agent 配置
$BIN mcp serve --project <项目目录>                 # 本地 MCP 工具端点（stdio JSON-RPC）
$BIN handoff new --project <项目> --from codex --to zcode --goal "..." --topic <任务线>
$BIN handoff list --project <项目> [--topic <任务线>] [--status <状态>] [--json]
$BIN skills validate <skill> --agent codex --verifier-agent dsh --role reviewed --case "..." --status passed
```

完整命令与参数见 [docs/CLI.md](docs/CLI.md)，外部集成契约见 [docs/INTEGRATION.md](docs/INTEGRATION.md)。

## 从源码构建

| 依赖 | 要求 |
|---|---|
| 系统 | macOS，Apple Silicon |
| Node.js / pnpm | ≥ 20 / 10.x |
| Rust | rustup stable（**用 `./scripts/cargo.sh` 包装器**，绕开过旧的系统 rustc） |
| Xcode CLT | `xcode-select --install` |

```bash
pnpm install
./scripts/cargo.sh test -p agenthub-core -p agenthub-cli   # Rust 272 项（core 82 unit + 142 integration + CLI 48）
./scripts/cargo.sh clippy --workspace --all-targets -- -D warnings   # 告警即错误
pnpm test                                                   # vitest 17 文件 / 103 项
pnpm build                                                  # vue-tsc + vite build
source scripts/cargo-env.sh && pnpm tauri dev               # 桌面开发
source scripts/cargo-env.sh && pnpm tauri build             # 产出 .app 与 .dmg（自动构建并打包 CLI sidecar）
```

> 单独执行 `./scripts/cargo.sh check -p agenthub` 前需先运行 `pnpm sidecar`（Tauri 构建脚本会校验 `externalBin`）。
> 验收脚本：`./scripts/v31_acceptance.sh`（32 项）、`./scripts/collab_verify.sh`（17 项）、`./scripts/stack_acceptance.sh`；依赖审计：`python3 scripts/osv_audit.py`。

## 数据与安全

- 数据都在 `~/.agenthub/`（SQLite + 内容寻址技能库 + 快照 + 备份），可用 `AGENTHUB_HOME` / `AGENTHUB_DATA_DIR` 隔离测试；`agenthub engine info` 会回报当前生效路径
- 对真实 Agent 目录的写入默认两步审批（`planHash` 绑定 + 一次性 token + 15 分钟 TTL）；每次写入前自动快照，可回滚；外部修改通过 CAS 拒绝覆盖
- MCP env / header 值只存 macOS Keychain，不进入计划 / 审计 / 诊断导出；诊断导出会脱敏 URL query、argv 秘密与主目录路径
- **备份 = 元数据库快照**（`VACUUM INTO` + SHA-256 manifest）；**不包含** library 内容文件、Keychain 值、Agent 原生配置
- 威胁模型、控制强度分级（确定性执行 / 环境依赖 / 仅提示 / 非目标）与残余风险见 [docs/SECURITY.md](docs/SECURITY.md)

### 当前状态（诚实标记，2026-12-25）

| 分类 | 内容 |
|---|---|
| **已验证** | Rust 272 + vitest 103 全绿；`clippy -D warnings` 通过；`surface_contract`（core 无 Tauri/HTTP 依赖、Tauri 命令 1:1、CLI 命令目录 56 个）；Engine API core 4 + CLI 4 端到端测试；`collab_verify.sh` 17/17、`v31_acceptance.sh` 32/32；备份恢复 / 篡改拒绝、handoff symlink 防护、计划目标白名单、崩溃恢复 staging 清理；CI 与 OSV 审计 |
| **未验证** | Apple 代码签名 / notarization；29 个声明式适配器真机 L4；真实 Keychain 正向写入；真实 MCP 配置写入；GUI 自动化；磁盘满 / kill 中断；Windows / Linux |
| **已知限制** | 「装完是否真的被 Agent 加载」尚无运行时验证 probe（当前校验文件/hash + 静态审计/依赖/影响 + 人工证据）；快照会复制目标配置文件（可能含明文 token）且不加密、无保留策略 / GC；备份为不加密的元数据库快照；MCP 定义无 CLI 创建入口；静态审计是启发式；应用未沙箱、不防同用户恶意进程 |

## 文档

- 架构与规划：[架构](docs/ARCHITECTURE.md) · [数据模型](docs/DATA-MODEL.md) · [PRD](docs/PRD.md) · [路线图](docs/ROADMAP.md) · [变更日志](docs/CHANGELOG.md)
- 集成与使用：[外部工具集成（Engine API v1）](docs/INTEGRATION.md) · [CLI](docs/CLI.md) · [跨 Agent 协作](docs/COLLAB.md)
- 适配器与验证：[适配器规格](docs/ADAPTER-SPEC.md) · [Agent 兼容性](docs/AGENT-COMPATIBILITY.md) · [验证方法论](docs/VALIDATION.md) · [安全设计](docs/SECURITY.md)
- 第三方许可：[THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md) · [THIRD_PARTY_NPM.txt](docs/THIRD_PARTY_NPM.txt) · [THIRD_PARTY_RUST.txt](docs/THIRD_PARTY_RUST.txt)

## 贡献

见 [CONTRIBUTING.md](CONTRIBUTING.md)：spec → plan → 实现，行为改动必须带测试（core 用 Rust，前端用 vitest），Conventional Commits。

## License

[MIT](LICENSE) · 版权所有者确认于 2026-10-29 · 依赖许可见 [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md)
