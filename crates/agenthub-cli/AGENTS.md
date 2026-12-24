# crates/agenthub-cli — CLI 规则

> CLI 是 `agenthub-core` 同一引擎的薄前端；行为一致靠调用同一个 `AgentHub`，不是复制规则。

- 默认只读/只打印计划；写 Agent 目录必须 `--yes`；`--dry-run` 永不写。
- 机器可读输出：v3.1 命令族（`operations preview|approve|apply|recover`、`agents inspect`、`backups restore` 等）失败走 `ApiResult` 信封（stderr）；退出码按 `contract.rs::ErrorCode::exit_code()`：0 成功 / 2 partial / 3 invalid / 4 冲突或计划过期 / 5 运行时或恢复。
- 审批角色固定传 `CallerRole::Cli`（`approve_operation_as` / `apply_operation_approved_as`）；不要新增绕过审批的写路径。
- 新增命令同步：
  1. `enum Commands`（及子命令 enum）与 dispatch；
  2. `docs/CLI.md` 示例；
  3. `crates/agenthub-cli/tests/*`（真实进程 + 隔离 `AGENTHUB_HOME`）；
  4. 重生成命令目录：`UPDATE_CONTRACT_CATALOG=1 ./scripts/cargo.sh test -p agenthub-core --test surface_contract`。
- 错误文本不得回显 secret（env/headers/token）；`--json` 模式 stdout 只输出 JSON。
