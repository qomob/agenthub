# 协作底座验证记录 — 2026-12-24

> 验证对象：L1 本地 MCP 端点 / 引导技能、L2 Context Handoff、L3 跨 Agent 验证 provenance 与过期降级。
> 方法：真实 `agenthub` CLI 二进制 + 独立临时 `AGENTHUB_HOME` 与临时项目；**不读写真实 `~/.agenthub`，不写任何真实 Agent 目录**。除 `agents list` 对 `/Applications` 的只读检测外，不接触真实环境。
> 可复现命令：`./scripts/collab_verify.sh`

## 1. 自动化验证结果（`scripts/collab_verify.sh`）

```text
PASS  catalog: 40 adapters, codex supportLevel=l4
PASS  projects add: registered
PASS  collab bootstrap plan-only: no write, exit 2
PASS  collab bootstrap --yes: deployed to codex and zcode
PASS  handoff new/list: JSON + Markdown generated
PASS  handoff show: markdown rendered
PASS  collab register-mcp: endpoint defined and distributed to codex
PASS  MCP stdio: handshake, 6 tools, read tools, handoff tools, request_change (planned only)
PASS  operations preview: planned, approval none, planHash matches
PASS  approve + apply: deployed after human approval
PASS  cross-agent validation: verifier key/version/role recorded
PASS  stale evidence: health downgraded and explained
PASS  agent health: staleValidationCount=1 for the upgraded verifier
PASS  concurrency: 6 parallel MCP handoff writes all succeeded
PASS  MCP limits: oversized message rejected, stream continues

ALL COLLAB VERIFICATION CHECKS PASSED
```

覆盖内容：

1. **适配器目录**：`agents list --json` 返回 40 个适配器；`codex` 支持等级 `l4`。
2. **项目授权**：`projects add` 登记临时项目。
3. **L1 引导技能**：`collab bootstrap` 无 `--yes` 退出码 2 且不写文件；`--yes` 经 `plan → apply` 部署到 codex 与 zcode，内容含 `agenthub_request_change`。
4. **L2 Handoff**：`handoff new` 生成 `<id>.json` + `<id>.md`；`handoff list` / `handoff show` 正确读取。
5. **L1 MCP stdio 会话**：真实子进程 `agenthub mcp serve --project <dir>`；`initialize` 回显协议、`notifications/initialized` 不响应、`tools/list` 返回 6 个工具；`agenthub_agents` / `agenthub_capabilities` / `agenthub_health` / `agenthub_handoff_write` / `agenthub_handoff_read` 均返回正确结果；`agenthub_request_change` 只返回 `operationId` + `planHash` + `approvalRequired: true`，**未写目标 Agent 目录**。
6. **人工审批闭环**：`operations preview`（planned / approval none / planHash 匹配）→ `operations approve --plan-hash` → `operations apply --token`，审批后才把 bootstrap 技能部署到 dsh。
7. **L3 跨 Agent 验证**：`skills validate --agent codex --verifier-agent dsh --role reviewed` 记录 verifier 及其版本；随后在临时 DB 中模拟 dsh 版本升级（0.2.1 → 0.3.0），`health` 中该证据 `stale=true`、健康原因出现「存在 1 条过期验收证据」，`health --agents` 中 dsh `staleValidationCount=1`。

## 2. 真实主机只读探测（附加观察）

在临时 `AGENTHUB_HOME` 下运行 `agents list --json` 与 `health --agents --record --json`（只读探测 `/Applications` 与既有版本记录，写入临时 DB）：

- 检测到本机已安装：`antigravity`（verification_required, l3）、`chatgpt`（l0）、`codex`（l4）、`dsh`（l4）、`qwen-work`（l4）、`trae-cn`（l4）、`workbuddy`（l4）、`zcode`（l4）；其余为 not_installed。
- 版本探测结果：`dsh = 0.3.0-rc.5`、`zcode = 4.2.1`、`codex = None`（未在本机找到可解析的版本）。
- 以上写入仅发生在临时 DB；未读取/修改真实 `~/.agenthub`。

## 3. 尚未验证（如实记录）

- **真实 Agent 作为 MCP 客户端**：Codex / DSH / ZCode 等实际启动并调用 `agenthub mcp serve` 的端到端链路尚未在本机执行（本验证使用真实 stdio 子进程 + 协议级客户端驱动）。需要在不影响用户真实配置隔离环境下逐一验证。
- **会话日志自动提取 handoff**：未实现。
- **GUI handoff 时间线**：Tauri 命令与 TS API 就绪，界面未接入。
