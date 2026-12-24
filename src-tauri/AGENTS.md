# src-tauri — Tauri 命令层规则

> 命令层只做参数转换与调用 `AgentHub`（`state.run` / `run_api` / `run_api_mut`），不含业务规则。

- 每个命令：`#[tauri::command(rename_all = "snake_case")]`；Rust 参数 snake_case、载荷字段 camelCase（`model.rs` 统一约定）。
- 新命令统一返回 `ApiResult<T>`（`run_api` / `run_api_mut`）；旧命令仍是 `Result<T, String>`，迁移时不要破坏现有前端调用。
- 审批类命令传 `CallerRole::Gui`（`approve_operation_as` / `apply_operation_approved_as`）。
- 新增命令必须：
  1. 写 `#[tauri::command]` 函数并加入 `tauri::generate_handler![...]`（1:1，`surface_contract` 测试抓未注册/未定义/非薄封装）；
  2. 在 `src/lib/api.ts`（+ `src/lib/types.ts`）补前端桥接；
  3. 重生成命令目录：`UPDATE_CONTRACT_CATALOG=1 ./scripts/cargo.sh test -p agenthub-core --test surface_contract`。
- 不提供任意 shell/文件读写命令；文件选择走 dialog 插件，打开链接走 opener；不引入远程脚本。
- 检查：`./scripts/cargo.sh check -p agenthub`。
