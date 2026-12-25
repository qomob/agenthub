# AgentHub 架构设计

> 状态基准：2026-10-20。本文以 `crates/agenthub-core/src`、`src-tauri/src/lib.rs` 的实际代码为准。
> 标记：**已验证** = 代码实现存在且本次阅读确认；**未验证** = 有代码但有已知缺陷或缺少运行验证；**未实现** = 尚无代码。
> 2026-12-25 增补：§8.4 变更路由表、§8.5 dispatch 端到端轨迹、Tauri 命令计数（73）、`CallerRole` 审批角色与目录级 `AGENTS.md`；命令目录见 [contract/COMMAND-CATALOG.md](contract/COMMAND-CATALOG.md)。

---

## 0. 一页总览

AgentHub 是「本地 Agent 能力控制中心（Capability Control Center）」：把 Skills、MCP 定义、插件清单集中登记，通过 **adapter + 事务化写入器** 分发，并用 **验证平台** 回答「能不能用、安不安全、更新后会不会坏」。核心不是文件同步器，而是四件事：

1. **能力注册表**（SQLite）：capability / version / installation 的事实记录；
2. **适配层**（`AgentAdapter` trait）：每个 Agent 的路径、格式、能力等级；
3. **事务化分发**（`ops::Executor`）：先计划、再预检、快照、写入、校验，失败逆序补偿；
4. **验证平台**（`audit`/`deps`/`impact`/`validation`/`agent_health`）：静态审计、依赖诊断、更新影响、人工证据、Agent 版本健康。

```
┌──────────────────────────────────────────────────────────────────────┐
│ 表现层                                                               │
│  Vue 3 UI (src/**，14 视图)  Tauri 命令层 (73 个命令)                │
│  CLI (crates/agenthub-cli，已实现，薄前端；health/audit/deps/...)     │
└───────────────────────────────┬──────────────────────────────────────┘
                                │ 同一入口：AgentHub 服务
┌───────────────────────────────▼──────────────────────────────────────┐
│ 领域服务层  crates/agenthub-core/src/service.rs (AgentHub)            │
│  bootstrap / settings / scan / import / plan / apply / rollback /     │
│  dashboard / doctor / profiles / plugins / MCP / health 门面          │
└───────┬──────────────┬───────────────┬───────────────┬───────────────┘
        │              │               │               │
┌───────▼──────┐ ┌─────▼──────┐ ┌──────▼───────┐ ┌─────▼──────────────┐
│ ops.rs       │ │ mcp.rs     │ │ skill.rs     │ │ scan.rs            │
│ 事务/快照/   │ │ 定义/发现/ │ │ 解析/校验/   │ │ 只读发现与缓存     │
│ 回滚/审计    │ │ codec/写回 │ │ 解压/克隆    │ │                    │
└──────────────┴─────────────┴──────────────┴──────────────────────┘
┌──────────────────────────────────────────────────────────────────────┐
│ 验证平台（只读/确定性）                                               │
│ audit.rs（静态规则）  deps.rs（环境/依赖）  impact.rs（更新影响）     │
│ validation.rs（健康状态机）  agent_health.rs（版本/路径健康）         │
└───────────────────────────────┬──────────────────────────────────────┘
                                │
┌───────────────────────────────▼──────────────────────────────────────┐
│ adapters/  AgentAdapter trait + 40 个内置适配器                     │
│            (builtin.rs 11 手写 + declarative.rs 29 声明式)          │
│ library.rs 中央库布局/备份    db.rs SQLite    util.rs 安全文件操作    │
└───────────────────────────────────┬──────────────────────────────────┘
                                    │
        ┌───────────────────────────▼───────────────────────────┐
        │ 存储：~/.agenthub/agenthub.db (SQLite)                │
        │      <library_root>/library/skills/... (+snapshots)   │
        │      各 Agent 的真实配置目录（只通过 ops 写入）        │
        └───────────────────────────────────────────────────────┘
```

---

## 1. 分层与模块职责

| 层 | 文件 | 职责 | 不做什么 |
|---|---|---|---|
| 命令层 | `src-tauri/src/lib.rs` | 73 个 `#[tauri::command]`（目录见 `docs/contract/COMMAND-CATALOG.md`）；管理 `AppState`；新命令走 `ApiResult` 信封 | 不含业务规则 |
| 外观/服务 | `service.rs` | 唯一业务入口；读设置、拼计划、调 Executor、组装 View；`import_scan_skills` 批量采纳 | 不直接写 Agent 配置（MCP 例外见 §7） |
| 外部引擎 API | `engine.rs` | Engine API v1 元数据与外部请求 façade（`engine_info` / `engine_request_skill` / `engine_request_mcp` / `engine_rollback`）；复用 service 的计划与审批链 | 不绕过审批、不直接写 Agent 目录 |
| API 契约 | `contract.rs` | `ApiResult` 信封、稳定 `ErrorCode`（含退出码/可重试）、canonical JSON + SHA-256 | 不承载业务规则 |
| 事务执行 | `ops.rs` | preflight → snapshot → apply → verify → record；失败补偿；rollback | 不解析 SKILL.md |
| MCP | `mcp.rs` | MCP 定义 CRUD、发现、计划、格式 codec、Keychain、配置写回 | 不管理 Skill |
| 协作底座 | `collab.rs` | L1 本地 MCP 工具端点（stdio JSON-RPC）、L2 handoff 文件、bootstrap 引导技能；只调用 service 层 | 不运行 Agent、不 approve/apply 计划、不写 Agent 目录 |
| Skill | `skill.rs` | frontmatter 解析/校验、目录发现、zip 解压、git clone、staging | 不决定装到哪 |
| 扫描 | `scan.rs` | 遍历各 Agent 的 skill roots，读 SKILL.md，刷新 `scan_results`；写 `rootSource` 分类 | 绝不写 Agent 目录 |
| 适配器 | `adapters/mod.rs` + `builtin.rs` | 路径/检测/能力声明/插件发现 | 不执行写入 |
| 中央库 | `library.rs` | 目录布局、版本存储、快照目录、完整备份 | 不持有数据库连接 |
| 持久化 | `db.rs` | SCHEMA_V1–V5、`PRAGMA user_version` 迁移（v5 = 跨 Agent verifier provenance）、所有 SQL | 不读文件系统 |
| 验证-静态审计 | `audit.rs` | 确定性规则、finding 排序/脱敏、symlink 不跟随 | 不执行脚本、不联网、不做 AI 评分 |
| 验证-依赖 | `deps.rs` | shebang runtime 探测、manifest 解析、MCP/凭据 unknown | 不安装依赖、不执行 skill 脚本 |
| 验证-影响 | `impact.rs` | 版本 diff、classes、风险、requiresRevalidation | 不做运行时验证 |
| 验证-状态机 | `validation.rs` | 由 audit/deps/validations/installed agents 推导 HealthState | 不自动判定通过 |
| Agent 健康 | `agent_health.rs` | `.app`/CLI 版本探测、2s 超时、baseline/changed | 不猜测版本 |
| 工具 | `util.rs` | hash、原子写、安全删除/复制、路径规范化 | 不含业务语义 |
| 运行时锁 | `runtime.rs` | 跨进程互斥（`<data_dir>/runtime.lock` 上的 flock）：修改类操作（apply/rollback/backup/restore）全程持有；进程死亡自动释放；忙时返回 `Blocked` 并指明持有者（kind+pid）。只读操作不加锁（已验证：`tests/runtime_lock.rs`） | 不排队等待、不做 owner 抢占 |
| 错误 | `error.rs` | 统一错误分类（Conflict/Blocked/Verification/ExternalModification…） | — |

**关键约束**：`adapters` 只描述「在哪、支持什么」，写入只由 `ops`/`mcp` 执行（`adapters/mod.rs:1-8`）。这样新增 Agent 不会绕过事务与安全逻辑。

**外部集成（Engine API v1）**：`engine.rs` 把同一套计划/审批/回滚能力开放给其他工具：CLI JSON（`agenthub engine info|request-skill|request-mcp|rollback --json`，统一 `ApiResult` 信封与退出码）、Rust crate（`AgentHub::engine_*`）、以及 MCP stdio 端点（只读 + 仅生成计划）。外部工具只生成待审批计划；写 Agent 目录仍必须走 `operations preview → approve(planHash) → apply(one-time token)`。契约与边界见 [INTEGRATION.md](INTEGRATION.md)。

---

## 2. 关键流程时序

### 2.1 启动与引导

```mermaid
sequenceDiagram
    participant T as Tauri AppState
    participant S as AgentHub
    participant D as Database
    participant L as Library
    participant A as adapters
    T->>S: AgentHub::open(CoreConfig::resolve())
    S->>D: Database::open(~/.agenthub/agenthub.db)
    D->>D: PRAGMA WAL / foreign_keys / migrate(user_version)
    S->>S: seed_defaults()（settings 默认值）
    S->>L: library.init()（skills/snapshots/staging/backups/logs）
    S->>A: all_adapters().detect(home)
    S->>D: upsert_agent(...) 逐个登记
    S->>D: seed_profiles()（4 个内置预设）
    S-->>T: Result<AgentHub>
```

实现：`service.rs:69-83`、`db.rs:428-455`、`library.rs:50-57`。注意启动**不会自动扫描**；`scan_on_startup` 只是设置项，由 UI 决定是否调用 `app_scan`（当前 `open()` 中没有扫描调用）。

### 2.2 扫描（只读）

```mermaid
sequenceDiagram
    participant U as UI/CLI
    participant S as service.scan()
    participant A as adapter
    participant K as skill.rs
    participant D as db
    U->>S: app_scan
    S->>S: sync_agents()
    loop 每个 Agent
        S->>A: detect(home)
        S->>A: resolved_skill_roots(home, record)
        S->>A: project_skill_roots(project)（每个已登记项目）
        loop 每个存在的 root
            S->>K: find_skill_dirs(root)（一层，跳过隐藏/node_modules）
            S->>K: read_skill_dir(dir)（frontmatter + hash）
            S->>D: find_capability("skill", slug)
            S->>D: find_version_by_hash(capability, hash)
            S->>D: 收集 ScanResultRow
        end
        S->>D: replace_scan_results(agent_id)（事务删除+插入）
    end
    S->>D: set_setting("last_scan_at")
    S-->>U: ScanReport{agents, duplicates, conflicts, invalid}
```

实现：`service.rs:419-433`、`scan.rs:18-229`、`skill.rs:275-306`。扫描只读 Agent 目录；唯一副作用是刷新 `scan_results`，并把每个发现的 `scope`（global/project/custom）写入该表（`scan.rs:137`、`scan.rs:177`）。按 slug 聚合内容：**同 slug 不同 hash** 计入 `conflicts` 并生成 warning；**同内容出现在多个 Agent** 计入 `duplicates`（这是正常分发结果，不算冲突）（`scan.rs:202-226`）。

### 2.3 导入

```mermaid
sequenceDiagram
    participant U as UI/CLI
    participant S as import_skill()
    participant K as skill.rs
    participant L as Library
    participant D as db
    U->>S: ImportRequest{source}
    S->>S: write_lock.lock()
    S->>L: library.init(); StagingDir::create(staging/)
    alt Folder / AgentDir
        S->>K: resolve_skill_folder（含 SKILL.md 或多候选冲突）
    else SkillMd
        S->>S: 复制到 staging/single/SKILL.md
    else Archive
        S->>K: extract_archive（zip 安全解压）
        S->>K: find_skill_dirs_recursive(depth 4)
    else Git
        S->>K: clone_git（depth 1，删除 .git）
        S->>K: find_skill_dirs_recursive(depth 3)
    end
    S->>K: read_skill_dir(source)（必填 name/description、hash、资源清单）
    S->>L: store_version(slug, hash, source)（copy → rename，不可变）
    S->>D: find_capability(skill, slug)
    alt 已存在相同 hash 版本
        S-->>U: 复用版本，created=false
    else 已有能力、新内容
        S->>D: insert_version + 更新 current_version_id + insert_source
    else 新能力
        S->>D: insert_capability + insert_version + insert_source
    end
    S-->>U: ImportResult{skill, version, created, warnings}
```

实现：`service.rs:614-860`、`skill.rs:341-523`、`library.rs:93-112`。导入完成后写入一条 `kind=import` 的 `operations` 记录，并追加 `logs/operations.log` 的 `event=import` 审计行（`service.rs:800-860`）；不产生文件型 PlanItem。

### 2.4 分发 apply（Skill，已实现）

```mermaid
sequenceDiagram
    participant U as UI/CLI
    participant S as service
    participant E as ops::Executor
    participant FS as 文件系统
    participant D as db
    U->>S: plan_install(request)
    S->>S: 解析 capability/version/strategy
    loop 每个目标 Agent
        S->>S: detect / pick_install_root / symlink 能力降级
        S->>FS: current_target_hash(target)
        S->>D: find_installation(agent, target)
        S->>S: 判定 create/replace/noop/conflict/blocked
    end
    S->>D: insert_operation(plan, status=planned, dry_run=1)
    S-->>U: OperationPlan
    U->>S: apply_operation(op_id, force)
    S->>S: write_lock.lock()
    S->>E: Executor.apply(plan, force)
    E->>E: preflight（绝对路径/冲突/外部修改）
    E->>FS: acquire_lock(library/.agenthub.lock)（fs2 跨进程）
    E->>D: update status=running
    loop 每个 item
        E->>FS: snapshot_target（dir/file/symlink/absent）
        E->>D: insert_snapshot
        E->>FS: copy(staging→rename) 或 symlink
        E->>FS: verify（SKILL.md 存在、hash、symlink 指向）
        E->>D: upsert_installation
    end
    alt 任一 item 失败
        E->>FS: 逆序 undo 已成功 item（恢复快照）
        E->>D: status=failed
    else 全部成功
        E->>D: status=success/partial
    end
    E-->>U: OperationResult
```

实现：`service.rs:886-1079`、`service.rs:1304-1323`、`ops.rs:79-427`、`ops.rs:510-592`。执行开始/结束/失败会追加 JSONL 审计（`ops.rs:117`、`ops.rs:198`、`ops.rs:235`），写入 `<library_root>/logs/operations.log`。

### 2.5 回滚

```mermaid
sequenceDiagram
    participant U as UI/CLI
    participant S as service
    participant E as ops::Executor
    participant D as db
    U->>S: rollback_operation(op_id)
    S->>S: write_lock.lock()
    S->>D: get_operation(op_id)
    S->>S: 校验 status ∈ {success, partial}，且无既有 rollback
    S->>D: list_snapshots(op_id)
    S->>D: insert_operation(kind=rollback, rollback_of=op_id)
    loop plan.items 逆序
        E->>E: undo_item（默认拒绝覆盖回滚后被外部修改的目标）
        E->>FS: restore_snapshot（absent/dir/file/symlink）
        E->>D: 恢复 previous_installation 或删除记录
    end
    E->>D: 更新 rollback 操作状态；原操作 status=rolled_back
    E-->>U: OperationResult
```

实现：`ops.rs:748-869`。回滚只允许一次；`undo_item` 会先比较当前 hash 与 `desired_hash`，不一致则报 `ExternalModification` 并拒绝覆盖（`ops.rs:697-710`）。

### 2.6 MCP 分发（计划已实现，执行路径有已知缺陷）

```mermaid
sequenceDiagram
    participant U as UI
    participant M as mcp.rs
    participant K as Keychain
    participant D as db
    U->>M: mcp_plan_distribute(server, agents)
    M->>D: 读取 mcp_definitions
    loop env_keys
        M->>K: get_secret(server_id, key)
        alt 缺失
            M->>M: warnings（阻塞需要该值的 Agent）
        end
    end
    loop 每个 Agent
        M->>M: 找支持「格式 + 传输 + 父目录可写」的目标
        M->>D: 读当前 entry + 既有安装记录
        M->>M: 判定 create/replace/noop/conflict/blocked
        M->>M: build_entry（把 Keychain 值写入 env）
    end
    M->>D: insert_operation(kind=mcp_distribute, plan)
    M-->>U: OperationPlan
    U->>M: operations_apply(op_id)
    Note over M: 执行已接通：kind 白名单包含 McpDistribute/McpRemove，<br/>apply_item 允许 install_kind="mcp_config"（ops.rs:80-90、314-320）<br/>MCP preflight 按「条目 hash」比较（ops.rs:220-260），<br/>不再把已有配置文件误判为外部修改；本次测试以非 force 通过
```

MCP 计划实现：`mcp.rs:809-1000`。目标选择条件：`supported_format`（JSON 任意路径 / `toml:mcp_servers`）、`transports.contains(transport)`、父目录存在且可写（`mcp.rs:834-842`）。**计划 payload 会剥离 env 值**：`plan_distribute` 用完整 entry 计算 desired hash，但持久化的 payload 用空 env 重新构建（`mcp.rs:883-890`、`mcp.rs:959`）；执行时（`apply_config_item`）才从 Keychain 重建完整 entry（`mcp.rs:1111-1122`）。写回实现：`mcp.rs:1081-1151`，流程是读全文件 → 替换/删除单条 entry → 原子写 → 回读校验条目 hash。

---

### 2.7 验证平台数据流（audit / deps / impact / health）

```mermaid
sequenceDiagram
    participant U as UI/CLI
    participant S as AgentHub
    participant A as audit.rs
    participant D as deps.rs
    participant I as impact.rs
    participant V as validation.rs
    participant DB as SQLite v2
    U->>S: skills audit / skills deps
    S->>A: audit_skill_dir(library version dir)
    A-->>S: status/risk/findings (不执行脚本)
    S->>DB: insert capability_audits
    S->>D: check_skill_dependencies(dir)
    D->>D: shebang runtime --version (2s) + manifests
    D-->>S: status/risk/items
    S->>DB: insert dependency_reports
    U->>S: skills impact (from v1, to v2)
    S->>I: analyze_impact(old_dir,new_dir)
    I-->>S: fileChanges/classes/risk/requiresRevalidation
    S->>DB: insert update_impacts
    S->>S: plan warnings += impact
    U->>S: skills validate / validations_record
    S->>DB: insert validation_runs + audit log
    U->>S: health / health_overview
    S->>DB: latest audit/deps/validations/installations
    S->>V: derive_health(audit,deps,validations,agents)
    V-->>S: HealthState + reasons
```

关键点：

- 审计/依赖每次运行都会**追加**历史行（`created_at DESC` 取最新）；impact 按 `(capability, from, to)` 缓存并可复用。
- `derive_health` 只读取**当前版本**证据；旧版本 `failed`/`passed` 不参与。
- 分发计划生成时会自动调用 `preview_update`，把 impact 摘要与 `requiresRevalidation` 写入 plan warnings（`service.rs:1130-1165`）。
- Agent 版本由 `agent_health.rs` 读取 `.app`/CLI，`record=true` 时写 `agent_versions`；同秒用 `rowid` 决胜（`db.rs:1807-1870`）。

---

### 2.8 扫描发现 → 批量采纳（0.4.0）

```mermaid
sequenceDiagram
    participant U as UI/CLI
    participant S as AgentHub
    participant SC as scan.rs
    participant DB as scan_results
    participant IMP as import_skill
    U->>S: skills scan
    S->>SC: 遍历 Agent roots + read SKILL.md
    SC->>SC: classify_root_source(path)
    SC->>DB: 每个发现写 scope + payload(rootSource/hash/size/…)
    U->>S: Skills「扫描发现」/ skills adopt
    S->>DB: list_scan_results（按 agent/paths 过滤）
    S->>S: 按 (slug, contentHash) 去重
    S->>S: 跳过只读 rootSource（默认）+ 已在库
    S->>IMP: import_skill(AgentDir)（复制到中央库）
    IMP-->>S: capability/version
    S-->>U: ScanImportResult{imported, skipped*, failed}
```

关键点：

- `rootSource` 来自 `adapters::classify_root_source`：`builtin`（包含 `builtin_skills`）、`marketplace`（`skills-marketplace`/`marketplace`）、`workspace`（路径含 `/work/`）、`connector`（`connectors/skills`）、`shared`（以 `.agents/skills` 结尾）、否则 `adapter`；custom root 为 `custom`，项目根为 `project`。
- 只读来源集合：`builtin/marketplace/workspace/connector`；默认跳过，需 `include_read_only_sources` 显式开启。
- 去重键是 `(slug, content_hash)`；同一内容跨 Agent 只导一次，同名不同内容形成多个 capability version（114 导入 → 111 capability 的情况正是如此）。
- 导入复用 `import_skill(ImportSource::AgentDir)`：只复制到中央库，不修改 Agent 目录；失败逐条进入 `failed`，不中断批次。
- `max_items` 默认 500（后端）/CLI `--max` 默认 200；`dry_run` 只计算 planned 导入，不写库。
- 审计：写 `skills.adopt_scan` JSONL（总候选/导入/跳过/失败/是否含只读），不含文件内容。

## 3. 事务、快照与一致性

### 3.1 事务边界

| 层 | 事务 | 说明 |
|---|---|---|
| SQLite 迁移 | `unchecked_transaction` | DDL + user_version 原子提交（`db.rs:448-453`） |
| 扫描缓存刷新 | 每 Agent 一个事务 | 先删后插（`db.rs:1356-1378`） |
| 文件操作 | **无数据库级事务** | 用「计划 → 快照 → 逐步执行 → 失败逆序补偿」模拟事务（见下） |
| 操作状态 | 单条 UPDATE | running / success / failed / rolled_back |

### 3.2 补偿式事务（saga）

`ops::Executor::apply` 是**补偿事务**，不是 ACID 事务：

1. `preflight` 对**所有** item 做静态校验（绝对路径、Blocked、Conflict、外部修改），不通过则一个字节都不写（`ops.rs:200-292`）。
2. 逐 item 执行；每个 item 执行前先快照（目录复制 / 文件复制 / 记录链接目标 / 记录 absent）。
3. 任一 item 失败：对已成功 item **逆序** `undo_item(force=true)`，恢复快照与数据库记录；操作标记 `failed`（`ops.rs:133-174`）。
4. Blocked 项在 apply 循环中记为 `skipped`，其余项继续执行；只要有 skipped，整体状态为 `partial`（`ops.rs:113-132`、`ops.rs:168-186`）。CLI 在门禁处更严格：计划含 blocked 时拒绝执行。
5. 回滚是独立操作行，原操作改 `rolled_back`；`can_rollback` 由 `operation_view` 计算（`service.rs:1271-1298`）。

### 3.3 快照实现细节

| 目标类型 | 快照动作 | 恢复动作 |
|---|---|---|
| 不存在 | 记 `kind=absent` | 删除当前目标 |
| 目录 | `copy_dir` 到 `snapshots/<op>/NNN-<name>` | `copy_dir` 回来 |
| 文件 | `fs::copy` | `fs::copy` 回来 |
| 符号链接 | 记下链接目标字符串 | 重建同名 symlink |

快照根：`<library_root>/snapshots/<operation_id>/`（`library.rs:76-78`）。**快照不加密、不脱敏**；如果目标配置文件里本来有 token，快照里也有。

### 3.4 校验（verify）

写入后立即验证（`ops.rs:510-552`）：

- 目标存在（`symlink_metadata`，不跟随链接）；
- `<target>/SKILL.md` 可读；
- 目录内容 hash 等于计划中的 `desired_hash`；
- symlink 模式下链接解析结果必须在库内源目录之下。

MCP 写回的校验是「回读单条目 canonical hash 是否等于 payload hash」（`mcp.rs:1081-1087`）。

---

## 4. 中央库与数据库布局（真实实现）

`library.rs:3-13` 的布局注释与代码完全对应：

```text
<library_root>/                     # 默认 ~/.agenthub，可在 Settings 改
├── agenthub.db                     # 注意：DB 在 data_dir，不在 library_root 变更后迁移
├── library/
│   └── skills/
│       └── <slug>/                 # safe_segment(name)，小写归一化
│           └── <hash12>/           # content_hash 前 12 位
│               ├── SKILL.md
│               └── ...             # 原始资源子树
├── snapshots/
│   └── <operation-id>/
│       ├── 000-<target-name>/      # 目录快照
│       └── 001-<target-name>       # 文件快照
├── backups/
│   └── backup-YYYYMMDD-HHMMSS/
│       ├── agenthub.db             # VACUUM INTO 的一致性副本
│       └── manifest.json           # id/createdAt/appVersion/libraryRoot/计数
├── staging/                        # staging-<uuid>，Drop 自动清理
└── logs/
    └── operations.log              # JSONL 审计：import / operation.start / finish / failed（无 secret）
```

实现：`library.rs:59-90`、`library.rs:93-112`、`library.rs:122-194`；审计写入：`ops.rs:24-44`。版本目录通过「staging 复制 → rename」落位，重复内容直接复用；并发导入的竞态用「rename 前再检查一次」缓解（`library.rs:106-110`）。

> 注意：`agenthub.db` 始终在 `data_dir`（`~/.agenthub/agenthub.db`）。把 library_root 改到别的磁盘时，数据库不跟着走；`change_library_root` 只复制旧库目录内容（`service.rs:391-415`）。DB 当前 `PRAGMA user_version=2`：v1 表 + `capability_audits`/`dependency_reports`/`update_impacts`/`validation_runs`/`agent_versions`（见 [DATA-MODEL.md §2](DATA-MODEL.md)）。

---

## 5. 并发与锁

| 锁 | 范围 | 实现 | 覆盖的路径 |
|---|---|---|---|
| 进程内写锁 | `AgentHub.write_lock: Mutex<()>` | `service.rs:65` | import、update_settings、update_agent_paths、upsert_profile、apply、rollback、create_backup |
| 跨进程库锁 | `<library_root>/.agenthub.lock` | `fs2::FileExt::lock_exclusive` | `Executor::apply`、`Executor::rollback`（`ops.rs:35-46`、`ops.rs:94`、`ops.rs:785`） |
| Tauri 状态锁 | `Mutex<Option<AgentHub>>` | `src-tauri/src/lib.rs:13-15` | 所有命令串行进入同一个 hub |

**没有加锁的写路径**：`mcp_upsert`、`mcp_import`、`mcp_set_secret`（Keychain 本身原子）、`delete_profile`、`mark_initialized`。这些路径不触发文件写入，但仍会写 SQLite；SQLite 自身用 WAL + busy_timeout=5s 处理并发（`db.rs:428-434`）。CLI 已实现（1324 行），与 GUI 共用 core；但 CLI 的 import/plan/backup 同样没有跨进程锁。

**已知风险**：`write_lock` 只在单进程内有效；同时开 GUI 与 CLI（两个进程）时，Agent 目录写入靠 `.agenthub.lock` 串行，但 import/staging、设置写入与 MCP 定义写入没有跨进程锁。

---

## 6. UI 与 CLI 复用同一 service

- Tauri 命令层每个函数只有一行：`state.run(|hub| hub.xxx())`（`src-tauri/src/lib.rs:40-50`），不含业务逻辑。
- CLI 已实现（`crates/agenthub-cli/src/main.rs`，1324 行），调用同一个 `AgentHub`；命令覆盖 doctor/agents/skills/mcp/operations/profiles/backup，统一「计划 → 打印 → `--yes` 才执行」协议。
- 两端的稳定契约是 `model.rs`：序列化统一 camelCase 字段、snake_case 枚举字符串（`model.rs:1-4`）；CLI 输出可直接复用这些结构。
- 因此 UI/CLI 的行为差异只能来自「调用了哪些 service 方法」，而不是两套实现。

---

## 7. 技术选型理由

| 选择 | 理由 | 代码证据 |
|---|---|---|
| Tauri 2 + Rust | 单机应用、无需服务端；Rust 侧统一文件/DB 安全边界 | `Cargo.toml`、`src-tauri/Cargo.toml` |
| Vue 3 + Pinia + Vue Router + vue-i18n + Tailwind 4 | 前端依赖已固定；i18n 为中文优先提供基础 | `package.json` |
| SQLite（rusqlite bundled） | 单文件、可备份、事务/WAL/外键齐全；bundled 避免系统库差异 | `db.rs:397-434` |
| `serde_json` + `preserve_order` | JSON 配置写回时尽量保持键顺序 | `Cargo.toml`（workspace） |
| `toml_edit` | Codex 的 `config.toml` 需要保留注释、顺序与无关表 | `mcp.rs:230-253` |
| `zip`（deflate） | 导入 `.zip` 技能包；配路径穿越/大小/条目数限制 | `skill.rs:373-473` |
| `fs2` | 跨进程 advisory 锁，防止两个实例同时改库 | `ops.rs:35-46` |
| `sha2` + `hex` | 内容寻址版本与漂移检测 | `util.rs:25-109` |
| `walkdir` | 目录遍历不跟 symlink，统一 hash/copy 语义 | `util.rs:65-109` |
| `thiserror` + `anyhow` | 核心错误分类 + 边界聚合 | `error.rs` |
| CLI 与 GUI 共用 core | 避免两套规则；`agenthub-core` 无 Tauri 依赖 | `crates/agenthub-core/Cargo.toml` |

---

## 8. 扩展点

### 8.1 新 Agent（adapter）

1. 在 `adapters/builtin.rs` 实现 `AgentAdapter`，提供 `id/key/name/vendor/detect/skill_roots/mcp_target_specs`，按证据设置 `symlink_support`/`plugin_support`/`restart` 提示。
2. 注册到 `all_adapters()`（`builtin.rs:22-34`）。
3. 在 `docs/AGENT-COMPATIBILITY.md` 补路径证据；在 `docs/ADAPTER-SPEC.md` 的矩阵中补一行。
4. 验收：`cargo test` 至少覆盖 detect 与 root 解析；`doctor()` 输出该 Agent 的 evidence。

### 8.2 新配置格式（codec）

MCP 的格式扩展点集中在 `mcp.rs`：

- `supported_format()`（`mcp.rs:111-113`）与 `SUPPORTED_FORMATS`（`mcp.rs:23`）；
- `read_entries` / `write_entries` 的 match 分支（`mcp.rs:142-258`）；
- `json_path_segments` 支持任意 `json:a.b.c` 路径；
- TOML 只有 `toml:mcp_servers` 一个固定格式。

新增格式（例如 DSH 的 Cordis YAML、ZCode 的 `mcp.servers` 以外的键）需要：新 format 字符串 → read/write 分支 → plan 的 `target_format` → 测试。**不要**把格式差异塞进 `build_entry` 的条件分支之外。

### 8.3 新能力类型（plugin 安装等）

当前 `CapabilityKind` 有 `plugin`，但只做只读发现；`plan_install` 明确拒绝非 skill（`service.rs:891-893`）。要支持插件分发，需要新增 install_kind、执行器分支、adapter 写入协议与回滚策略——属于架构级扩展，不建议在 MVP 内做。

### 8.4 变更路由表（Where does X go?，2026-12-25）

先看目录级规则：`crates/agenthub-core/src/AGENTS.md`、`crates/agenthub-core/src/adapters/AGENTS.md`、`crates/agenthub-cli/AGENTS.md`、`src-tauri/AGENTS.md`。命令全集由 `surface_contract` 测试生成在 [contract/COMMAND-CATALOG.md](contract/COMMAND-CATALOG.md)。

| 你要改什么 | 去哪里 | 必须同步 |
|---|---|---|
| 新/改 Agent 适配器（路径、检测、能力） | `adapters/builtin.rs` 或 `adapters/declarative.rs` → `all_adapters()` | `docs/ADAPTER-SPEC.md` 矩阵、`docs/AGENT-COMPATIBILITY.md` 证据、`tests/adapters_catalog.rs` / `adapters_extended.rs` |
| 新 MCP 配置格式 / codec | `mcp.rs`：`SUPPORTED_FORMATS`、`read_entries`、`write_entries` | `tests/mcp.rs`、计划的 `target_format` 分支、`docs/DATA-MODEL.md` |
| 事务 / 快照 / 回滚 / preflight | `ops.rs`：`Executor::{apply, preflight, apply_item, snapshot_target, verify, undo_item, rollback, recover}`、`plan_digest` | `tests/v31_operations.rs`、`tests/lifecycle.rs`、`tests/conflict.rs`；入口仍经 `service.rs` + `runtime::acquire` |
| 审批 / apply 入口、角色、token | `service.rs::{approve_operation_as, apply_operation_approved_as}`、`model.rs::{CallerRole, ApprovalGrant, OperationView}` | CLI 传 `CallerRole::Cli`、Tauri 传 `CallerRole::Gui`；`tests/v31_operations.rs`、`crates/agenthub-cli/tests/v31_contract.rs`；`docs/SECURITY.md` |
| 新 CLI 命令 | `crates/agenthub-cli/src/main.rs`：`enum Commands` + 子命令 enum + dispatch + `cmd_*` | `docs/CLI.md`、`crates/agenthub-cli/tests/*`、重生成命令目录（`UPDATE_CONTRACT_CATALOG=1 ./scripts/cargo.sh test -p agenthub-core --test surface_contract`） |
| 新 Tauri 命令 | `src-tauri/src/lib.rs`：`#[tauri::command]` + `tauri::generate_handler![...]` | `src/lib/api.ts`、`src/lib/types.ts`、命令目录、`surface_contract` 测试（1:1 + 薄封装检查） |
| 新错误 / API 契约 | `error.rs` 变体、`contract.rs` 的 `ErrorCode` / `ApiResult<T>` | `ErrorCode::from(&Error)` 映射、`exit_code`、`docs/CLI.md`、v3.1 契约测试 |
| 持久化 schema 变更 | `db.rs`：新增 `SCHEMA_V6` + `migrate()` 分支 + 行结构 / `*_COLUMNS` | `docs/DATA-MODEL.md`、迁移备份测试（`tests/v31_operations.rs`）；只加不改既有列 |
| 跨进程互斥 / 锁 | `runtime.rs`（`acquire(kind)`）、`ops.rs::acquire_lock` | `tests/runtime_lock.rs`；任何新修改类入口先拿 runtime lock，只读路径禁止加锁 |
| 验证规则（审计/依赖/影响/健康） | `audit.rs` / `deps.rs` / `impact.rs` / `validation.rs` / `agent_health.rs` | `docs/VALIDATION.md`、对应单测；保持只读/确定性/不执行脚本/不联网 |
| 协作 MCP 工具 / handoff | `collab.rs`（`tool_definitions` + `dispatch_tool`） | `docs/COLLAB.md`、`tests/collab.rs`、`tests/collab_cli.rs`；「只计划不审批、不写 Agent 目录」不可破 |
| 安全边界 / 脱敏 | `util.rs`（路径/原子写）、`redact.rs`（诊断导入导出脱敏）、`skill.rs`（zip/git 边界） | `docs/SECURITY.md` §0.1 控制分级、`tests/safety_fixes.rs`、`tests/security_zip.rs` |
| 内置 agenthub skill / MCP 引导 | `skills/agenthub/{SKILL.md, references/*}`（`collab.rs` 用 `include_str!` 嵌入） | `ensure_bootstrap_skill`、`tests/collab.rs`、`docs/COLLAB.md` |

### 8.5 一条 dispatch 的端到端轨迹（plan → approve → apply）

以 `agenthub operations`（CLI）或 GUI 的计划安装为例，同一条路径：

1. **规划**：`plan_install`（`service.rs`）逐目标解析 adapter root / 当前 hash / 决策 `create|replace|noop|conflict|blocked` → `persist_plan` 写 `operations.plan`、`plan_hash = ops::plan_digest(...)`（只覆盖语义字段：target/action/strategy/hashes/ids/payload）、`approval_expires_at`；`approval_state = "none"`。
2. **审批**：`agenthub operations approve <id> --plan-hash <hash>`（→ `approve_operation_as(CallerRole::Cli, …)`）或 GUI `operations_approve`（→ `CallerRole::Gui`）。校验状态为 `planned`、`expected_plan_hash` 等于持久化 hash 且等于重新计算的 `plan_digest`；生成一次性 token，只存 SHA-256，TTL 15 分钟，`approved_by = local-user(cli|gui)`，写 `operation.approved` 审计事件（带 `callerRole`）。`CallerRole::Mcp` / `Remote` 不进入任何读写，直接 `Error::Blocked`。
3. **执行**：`operations apply <id> --token <otp>` / GUI `operations_apply_approved` → `apply_operation_approved_as(role, …)`：持有 `write_lock` + `runtime::acquire`；校验状态 ∈ {planned, running}、plan_hash、token 常量时间比较、TTL；置 `running` 后调 `Executor::apply(plan, force)`。
4. **`Executor::apply`（`ops.rs`）**：
   - `preflight`：对所有 item 做静态校验（绝对路径、冲突、外部修改），任一失败则**零写入**返回；
   - `acquire_lock(<library_root>/.agenthub.lock)`（跨进程快速失败式互斥）→ 写 `operation.start` JSONL → 建快照目录；
   - 每个 item：`insert_operation_step(applying)` → `apply_item`（`snapshot_target` → 原子写/复制/链接 → `verify`：存在、`SKILL.md` 可读、内容 hash、symlink 指向库内；MCP 为回读条目 hash）→ `finish_operation_step(applied|skipped|failed, error_code)`；
   - 任一 item 失败：对已成功 item 逆序 `undo_item(previous, false)`（只撤销仍匹配本次写入的目标）；无法自动撤销 → `NeedsManualRecovery`，保留外部修改；
   - 全部完成：`update_operation_status(success|partial)` + `operation.finish` JSONL（只记 id/kind/status/items，不记 secret/正文）。
5. **审计与恢复**：`audit_events` 记录 `operation.approved`（actor=`local-user(cli|gui)`）与证据类事件；`operations preview` 读 `OperationView`（含 `planHash`、`approvalState`、`approvedBy`、`steps`）；`operations recover`（`ops::recover`）按 journal 续作/补偿；`rollback_operation` → `Executor::rollback` 建 `kind=rollback` 新操作、逆序恢复快照、拒绝覆盖回滚后被外部改过的目标。

---

## 9. 已知缺陷与限制（按严重度）

| # | 问题 | 证据 | 影响 |
|---|---|---|---|
| 1 | MCP 删除会留下空表/空对象 | `write_entries` 在删除后仍保留 `[mcp_servers]` 空表（TOML）或空 `servers` 对象（JSON）（`mcp.rs:203-277`） | 文件产生少量格式噪音；不丢数据 |
| 2 | ~~MCP headers 明文入库/入配置~~ **已修复（0.5.0）** | headers 值只存 Keychain、DB 行只存 header 名（值置空）；计划 payload 剥离 headers、执行时重建；写入目标 Agent 配置时仍为明文（协议所需，UI 已警示） | 残余：目标配置文件明文 |
| 3 | `record_snapshots` 是空实现 | `ops.rs:744-747` | 实际依赖逐 item 已写入的快照行；不会补漏 |
| 4 | ~~白名单根最终断言缺失~~ **已修复（0.6.0）** | `AgentHub::validate_plan_targets`（`service.rs`）在 approve/apply 前校验 adapter 安装根 / 自定义 skill 根 / MCP 目标 / 已记录 installation | 自定义 skill 根由用户显式登记 |
| 5 | 项目级安装语义 | `pick_install_root` 只区分 custom/global（`service.rs:1081-1108`），项目根按 custom root 处理 | `installations.scope` 可写 global/custom；项目级独立流程未实现 |
| 6 | `scan_on_startup` 未在核心启动时生效 | `service.rs:117` 仅种值；`open()` 不扫描 | UI 在 `App.vue` 中按设置触发扫描；核心本身不自动扫描 |
| 7 | 核心纯函数仍有覆盖缺口 | Rust 272（core 82 unit + 142 integration + CLI 48，含 engine_api core 4 + CLI 4）、前端 103（2026-12-25） | 已有大量单测；仍非全量穷举 |
| 8 | ~~完整备份无恢复路径~~ **已修复（0.5.x → 0.6.0）** | `service.rs::restore_backup`（校验 manifest/checksum/integrity、安全备份、原子替换）；`tests/v31_operations.rs::backup_restore_round_trip_creates_safety_copy` / `restore_rejects_tampered_or_invalid_backups_without_touching_live_db` | 备份目录按用户权限保护（0700/0600） |
| 9 | 签名/公证 | 0.6.0 DMG 构建验证（2026-12-25，`AgentHub_0.6.0_aarch64.dmg`）；实测 `codesign` 为 adhoc、无 TeamIdentifier、`stapler validate` 无票据 | 分发给他人前需 Developer ID 签名 + notarization |
| 10 | `doctor().home` 命名 | `service.rs` 返回 `data_dir` | 字段名为历史遗留，实际是数据目录；文档/UI 标注为「数据目录」 |
| 11 | 静态审计是启发式 | `audit.rs` 规则匹配 | 可能漏报/误报；不是完备安全证明，不执行脚本/不联网 |
| 12 | 人工证据是用户输入 | `validation_runs.notes/evidence` | 真实性由用户负责；不自动判定通过、不做防伪 |
| 13 | MCP/凭据静态 unknown | `deps.rs` | 无法证明 server 可连接/凭据有效；需 MCP 管理器单独验证 |
| 14 | Agent 版本探测依赖 bundle/CLI | `agent_health.rs` | 非标准打包可能无版本；显示未知，不猜测 |

> 2026-10-20 15:24–16:24 期间已修复并验证：MCP 非 force preflight、MCP 执行接通、删除 stale key、MCP env 计划脱敏、`installations.scope` 记录、`scan_results.scope` 写入、import 审计、JSONL 操作日志、zip 绝对路径拒绝；第二轮新增 DB v2、静态审计/依赖/影响/人工证据、Agent 版本健康与 same-second 排序修复；见 [CHANGELOG.md](CHANGELOG.md)。

---

## 9.5 状态标记（已验证 / 未验证 / 已知限制）

- **已验证**：分层/事务/快照/回滚与 CLI 复用；验证平台（audit/deps/impact/validation/agent_health）与 DB v2→v5 迁移；**真实 Mac 验收**（历史见 [VALIDATION.md](VALIDATION.md)）；GUI（隔离 home）运行（历史）；2026-12-25：Rust 272、前端 103、`collab_verify` 17/17、备份/恢复与篡改拒绝、handoff symlink 防护、计划目标白名单、崩溃恢复 staging 清理、CLI sidecar `agenthub-cli` 随 `.app` 分发、CI/OSV 审计；**Engine API v1**（`engine info|request-skill|request-mcp|rollback` 的 `ApiResult` 信封、仅通过 CLI JSON 的 request→preview→approve→apply→rollback 端到端测试、契约文档 `docs/INTEGRATION.md`）。
- **未验证**：签名/公证（DMG 已产出，adhoc 签名）、GUI 自动化、真实 Keychain 正向写入、真实 MCP 配置写入、磁盘满、真实 Agent MCP 客户端端到端、非 macOS。
- **已知限制**：见上表（静态审计启发式、人工证据用户输入、MCP headers 写入配置文件时明文、项目级安装语义、未签名/公证）。

## 10. 交叉链接

- 数据表与字段：[DATA-MODEL.md](DATA-MODEL.md)
- 适配器契约与 11 个 Agent：[ADAPTER-SPEC.md](ADAPTER-SPEC.md)
- 安全边界：[SECURITY.md](SECURITY.md)
- 页面与交互：[UI-SPEC.md](UI-SPEC.md)
- 测试基线：[TEST-PLAN.md](TEST-PLAN.md)
- 本机证据：[AGENT-COMPATIBILITY.md](AGENT-COMPATIBILITY.md)、[REFERENCE-STUDY.md](REFERENCE-STUDY.md)
