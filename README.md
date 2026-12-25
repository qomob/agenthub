<div align="center">

<img src="assets/logo.svg" alt="AgentHub" width="72">

# AgentHub · Capability Control Center

**本机 Agent 能力控制中心** — 集中登记散落在各 AI Agent 目录里的 Skills / MCP / 插件，事务化分发、快照回滚、验证留痕。

`macOS 11+ · Apple Silicon` · [下载安装包](https://github.com/qomob/agenthub/releases/latest) · License: [MIT](LICENSE)

</div>

---

AgentHub 是**本地优先**的 macOS 桌面应用（Tauri 2 + Vue 3 + Rust + SQLite）：无账号、无云端、无遥测。GUI 与 CLI 共用同一个 `agenthub-core` 引擎，行为一致。

## 界面截图

| 仪表盘 | Onboarding（隐私与文件访问） | 健康验证 |
|---|---|---|
| ![仪表盘](docs/evidence/gui-dashboard-app-only.png) | ![Onboarding](docs/evidence/gui-onboarding-app-only.png) | ![健康验证](docs/evidence/gui-health-app-only.png) |

## 它解决什么问题

Skills 和 MCP 配置散落在 `~/.codex`、`~/.trae`、`~/.workbuddy` 等各自的目录里，格式互不相同，装没装、装了哪个版本、更新会不会弄坏现有环境，全靠人记。AgentHub 把这些变成一张清单：

- **扫描发现**：只读扫描所有已登记 Agent 的技能根与 MCP 配置，跨 Agent 按 `(slug, 内容哈希)` 去重
- **中央库**：一份不可变版本（`library/skills/<slug>/<hash12>`），Agent 目录只是部署副本
- **事务化分发**：计划 → 预检 → 快照 → 写入 → 校验 → 日志；失败自动逆序补偿，支持操作级回滚
- **两步审批**：对真实 Agent 目录的写入需要 plan_hash 绑定的一次性 approval token（15 分钟过期）；目标被外部修改时 CAS 拒绝、不覆盖
- **验证留痕**：静态审计 + 依赖诊断 + 更新影响分析 + 人工验证证据；「安装 ≠ 可用 ≠ 已验证」
- **跨进程互斥**：GUI 与 CLI 并发修改共享数据库/Agent 目录时互斥，锁随进程崩溃自动释放
- **隐私边界**：诊断导出自动剥离 URL query、argv 秘密与主目录路径；MCP header 值只存 macOS Keychain
- **跨 Agent 协作（L1–L3）**：本地 MCP 工具端点（`agenthub mcp serve`）、文件化 Context Handoff（`.agenthub/handoffs/`）、跨 Agent 验证 provenance 与过期证据检测；只读默认、变更仅生成待人工批准的计划

## 外部工具集成（Engine API v1）

事务引擎开放给其他工具复用：外部管理器 / IDE 插件 / 脚本可通过 **CLI JSON**（`engine` 命令 + `operations` 命令，统一 `ApiResult` 信封与退出码）、**Rust crate**（`AgentHub::engine_*`）或 **MCP 端点** 接入，而不必自己实现计划、审批绑定、CAS、回滚与恢复。

```bash
agenthub --json engine info                         # 契约版本 / schema / 审批策略 / 操作目录 / 适配器摘要
agenthub --json engine request-skill --path <skill> --agents codex,workbuddy
agenthub --json operations preview <operation-id>   # 给人看计划、planHash、warning
agenthub --json operations approve <operation-id> --plan-hash <hash>
agenthub --json operations apply <operation-id> --token <one-time-token> --idempotency-key <key>
agenthub --json engine rollback <operation-id>      # 或 `last`
```

`request-*` 只写库/计划，**不写 Agent 目录**；写入仍必须经 plan-hash 审批 + 一次性 token；`Mcp`/`Remote` 角色在 MCP 端默认拒绝。详见 [docs/INTEGRATION.md](docs/INTEGRATION.md)。

## 跨 Agent 协作底座（L1–L3）

- **L1 本地 MCP 端点**：`agenthub mcp serve` 暴露 6 个工具（agents / capabilities / health / handoff read/write / request_change）；只读为主，`request_change` 只生成计划（`operationId` + `planHash`），必须由人批准，每次工具调用写审计
- **L2 Context Handoff**：`<project>/.agenthub/handoffs/<id>.json|md`，交接单包含 goal / status / from_agent / to_agent / topic / parent_id / done / changed_files / decisions / open_questions / next_steps / verification；`topic` + `parent_id` 把交接串成任务线，列表可按 status/from/to/topic/query/limit 过滤，写入返回 `similarHandoffs` 去重提示；项目必须是已登记 project root
- **L3 跨 Agent 验证**：`validation_runs` 增加 verifier agent + 版本 + 角色（implemented / reviewed / tested / verified）；verifier Agent 升级后证据自动标 `stale`，不计入已通过并由健康结论提示重新验证
- **引导技能 + 自身端点注册**：`agenthub collab bootstrap --agents codex,zcode --yes` 分发引导技能；`agenthub collab register-mcp --agents codex,zcode --yes` 把 AgentHub 本地 MCP 端点（`<binary> mcp serve`）写入目标 Agent 的 MCP 配置

详见 [docs/COLLAB.md](docs/COLLAB.md)。

## 支持的 Agent（40 个内置适配器）

**已在本机实证（11）**：Codex · ChatGPT · TRAE (International) · TRAE CN · ZCode · WorkBuddy · DeepSeek Harness · Claude Code · Cursor · Qwen Work · Doubao Work

**声明式目录（29，基于上游文档与同类工具清单；真机验证前状态为 `VerificationRequired`，支持等级最高 L3）**：

- P0：Gemini CLI · OpenCode · GitHub Copilot CLI · Cline · Goose · Crush · Kimi Code · MiniMax Code · CodeBuddy CLI · Qoder CLI · Qoder CN · Qwen Code · iFlow CLI
- P1：Antigravity · Grok Build · Pi · Oh My Pi · Hermes Agent · OpenClaw · Windsurf · Kiro CLI · Droid · Amp · OpenHands · Warp · Kilo Code · Roo Code · Continue
- P2：Shared Agent Skills (`.agents`) 通用共享根

每个适配器在 `AgentView.supportLevel` 声明能力等级：**L0** 检测 · **L1** 扫描 · **L2** 技能部署 · **L3** MCP · **L4** 真机验证。未验证的能力显式标 `Unverified` / `VerificationRequired`，不做假装集成。详见 [docs/ADAPTER-SPEC.md](docs/ADAPTER-SPEC.md)。

## 安装

从 [Releases](https://github.com/qomob/agenthub/releases/latest) 下载 `AgentHub_0.6.0_aarch64.dmg`，打开后把 **AgentHub.app** 拖入 `Applications`。

> 当前构建未做 Apple 签名与公证，首次打开 Gatekeeper 会提示无法验证：在 Finder 中**右键 AgentHub.app → 打开**，或执行 `xattr -cr /Applications/AgentHub.app`。

**应用自带 CLI**：安装后的包内包含 `agenthub-cli`（`/Applications/AgentHub.app/Contents/MacOS/agenthub-cli`），提供 `mcp serve`、`collab bootstrap`、`collab register-mcp`、`handoff`、`projects` 等命令，无需安装 Rust 工具链。可链接到 PATH：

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

$BIN doctor              # 本机诊断（库、数据库、Agent 检测）
$BIN agents list         # 已登记 Agent 与安装状态
$BIN skills scan         # 只读扫描所有 Agent 技能根
$BIN skills import --path <目录|zip|SKILL.md>   # 导入中央库
$BIN skills install <skill-id> --agents codex   # 先打印计划，加 --yes 才写入
$BIN backup create       # 元数据库备份

# 跨 Agent 协作底座（L1–L3）
$BIN projects add <项目目录>                        # 登记项目根（handoff / 项目级扫描）
$BIN collab bootstrap --agents codex,zcode --yes    # 给 Agent 安装 AgentHub 引导技能
$BIN collab register-mcp --agents codex,zcode --yes  # 把 AgentHub MCP 端点注册进 Agent 配置
$BIN mcp serve --project <项目目录>                 # 本地 MCP 工具端点（stdio JSON-RPC）
$BIN handoff new --project <项目> --from codex --to zcode --goal "..." --topic <任务线>
$BIN handoff list --project <项目> [--topic <任务线>] [--status <状态>] [--json]
$BIN skills validate <skill> --agent codex --verifier-agent dsh --role reviewed --case "..." --status passed
```

完整命令与参数见 [docs/CLI.md](docs/CLI.md)。

## 从源码构建

| 依赖 | 要求 |
|---|---|
| 系统 | macOS，Apple Silicon |
| Node.js / pnpm | ≥ 20 / 10.x |
| Rust | rustup stable（**用 `./scripts/cargo.sh` 包装器**，绕开过旧的系统 rustc） |
| Xcode CLT | `xcode-select --install` |

```bash
pnpm install
./scripts/cargo.sh test -p agenthub-core -p agenthub-cli   # Rust 测试
pnpm test                                                   # 前端测试
source scripts/cargo-env.sh && pnpm tauri dev               # 桌面开发
source scripts/cargo-env.sh && pnpm tauri build             # 产出 .app 与 .dmg（自动构建并打包 CLI sidecar）
```

> 单独执行 `./scripts/cargo.sh check -p agenthub` 前需先运行 `pnpm sidecar`（Tauri 构建脚本会校验 `externalBin`）。

## 数据与安全

- 数据都在 `~/.agenthub/`（SQLite + 内容寻址技能库 + 快照 + 备份），可用 `AGENTHUB_HOME` / `AGENTHUB_DATA_DIR` 隔离测试
- 对真实 Agent 目录的写入默认两步审批；每次写入前自动快照，可回滚
- 已知限制（未签名、备份不含 Keychain 值等）与威胁模型见 [docs/SECURITY.md](docs/SECURITY.md)

## 文档

[架构](docs/ARCHITECTURE.md) · [数据模型](docs/DATA-MODEL.md) · [适配器规格](docs/ADAPTER-SPEC.md) · [验证方法论](docs/VALIDATION.md) · [跨 Agent 协作](docs/COLLAB.md) · [变更日志](docs/CHANGELOG.md) · [CLI](docs/CLI.md)

## 贡献

见 [CONTRIBUTING.md](CONTRIBUTING.md)：spec → plan → 实现，行为改动必须带测试（core 用 Rust，前端用 vitest），Conventional Commits。

## License

[MIT](LICENSE) · 版权所有者确认于 2026-10-29 · 依赖许可见 [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md)
