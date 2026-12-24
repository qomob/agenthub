//! AgentHub Tauri command surface.
//!
//! These commands are thin wrappers over `agenthub_core::AgentHub`, which is the
//! same engine used by the `agenthub` CLI. Command argument names are snake_case
//! (see `rename_all`); all payload fields are camelCase.

use std::sync::Mutex;

use agenthub_core::contract::{ApiError, ApiResult, ErrorCode};
use agenthub_core::model::*;
use agenthub_core::optimizer::{
    OptimizerReport, OptimizerScenarioResult, OptimizerSettings,
    ScenarioAction,
};
use agenthub_core::{AgentHub, CoreConfig};
use tauri::State;

struct AppState {
    hub: Mutex<Option<AgentHub>>,
    init_error: Mutex<Option<String>>,
}

impl AppState {
    fn new() -> Self {
        match CoreConfig::resolve() {
            Ok(config) => match AgentHub::open(config) {
                Ok(hub) => AppState {
                    hub: Mutex::new(Some(hub)),
                    init_error: Mutex::new(None),
                },
                Err(err) => AppState {
                    hub: Mutex::new(None),
                    init_error: Mutex::new(Some(format!(
                        "AgentHub could not open its local database: {err}"
                    ))),
                },
            },
            Err(err) => AppState {
                hub: Mutex::new(None),
                init_error: Mutex::new(Some(format!("Cannot resolve home directory: {err}"))),
            },
        }
    }

    fn run<T>(&self, action: impl FnOnce(&AgentHub) -> agenthub_core::Result<T>) -> Result<T, String> {
        let guard = self.hub.lock().map_err(|_| "state lock poisoned".to_string())?;
        let hub = guard.as_ref().ok_or_else(|| {
            self.init_error
                .lock()
                .ok()
                .and_then(|error| error.clone())
                .unwrap_or_else(|| "AgentHub is not initialized".to_string())
        })?;
        action(hub).map_err(|err| err.to_string())
    }

    /// v3.1 contract surface: every command returns the unified
    /// `ApiResult<T>` envelope instead of a bare string error. The same
    /// envelope (and error codes) is used by the CLI JSON mode.
    fn run_api<T>(
        &self,
        action: impl FnOnce(&AgentHub) -> agenthub_core::Result<T>,
    ) -> ApiResult<T> {
        let guard = match self.hub.lock() {
            Ok(guard) => guard,
            Err(_) => {
                return ApiResult::failure(ApiError::new(
                    ErrorCode::Internal,
                    "state lock poisoned",
                ))
            }
        };
        let Some(hub) = guard.as_ref() else {
            let message = self
                .init_error
                .lock()
                .ok()
                .and_then(|error| error.clone())
                .unwrap_or_else(|| "AgentHub is not initialized".to_string());
            return ApiResult::failure(ApiError::new(ErrorCode::Internal, message));
        };
        ApiResult::from_result(action(hub))
    }

    /// Same contract as `run_api`, but with mutable access for operations that
    /// replace the database file (backup restore).
    fn run_api_mut<T>(
        &self,
        action: impl FnOnce(&mut AgentHub) -> agenthub_core::Result<T>,
    ) -> ApiResult<T> {
        let mut guard = match self.hub.lock() {
            Ok(guard) => guard,
            Err(_) => {
                return ApiResult::failure(ApiError::new(
                    ErrorCode::Internal,
                    "state lock poisoned",
                ))
            }
        };
        let Some(hub) = guard.as_mut() else {
            let message = self
                .init_error
                .lock()
                .ok()
                .and_then(|error| error.clone())
                .unwrap_or_else(|| "AgentHub is not initialized".to_string());
            return ApiResult::failure(ApiError::new(ErrorCode::Internal, message));
        };
        ApiResult::from_result(action(hub))
    }
}

// ---------------------------------------------------------------------------
// Bootstrap / settings
// ---------------------------------------------------------------------------

#[tauri::command(rename_all = "snake_case")]
fn app_bootstrap(state: State<'_, AppState>) -> Result<Bootstrap, String> {
    state.run(|hub| hub.bootstrap())
}

#[tauri::command(rename_all = "snake_case")]
fn app_dashboard(state: State<'_, AppState>) -> Result<Dashboard, String> {
    state.run(|hub| hub.dashboard())
}

#[tauri::command(rename_all = "snake_case")]
fn app_settings(state: State<'_, AppState>) -> Result<AppSettings, String> {
    state.run(|hub| hub.settings())
}

#[tauri::command(rename_all = "snake_case")]
fn app_update_settings(
    state: State<'_, AppState>,
    update: SettingsUpdate,
) -> Result<AppSettings, String> {
    state.run(|hub| hub.update_settings(update))
}

#[tauri::command(rename_all = "snake_case")]
fn app_mark_initialized(state: State<'_, AppState>) -> Result<AppSettings, String> {
    state.run(|hub| hub.mark_initialized())
}

#[tauri::command(rename_all = "snake_case")]
fn app_doctor(state: State<'_, AppState>) -> Result<DoctorReport, String> {
    state.run(|hub| hub.doctor())
}

#[tauri::command(rename_all = "snake_case")]
fn app_project_roots(state: State<'_, AppState>) -> Result<Vec<String>, String> {
    state.run(|hub| {
        hub.project_roots()
            .map(|roots| roots.iter().map(|path| path.to_string_lossy().to_string()).collect())
    })
}

#[tauri::command(rename_all = "snake_case")]
fn app_set_project_roots(
    state: State<'_, AppState>,
    roots: Vec<String>,
) -> Result<Vec<String>, String> {
    state.run(|hub| hub.set_project_roots(roots))
}

// ---------------------------------------------------------------------------
// Agents & scan
// ---------------------------------------------------------------------------

#[tauri::command(rename_all = "snake_case")]
fn agents_list(state: State<'_, AppState>) -> Result<Vec<AgentView>, String> {
    state.run(|hub| hub.list_agents())
}

#[tauri::command(rename_all = "snake_case")]
fn agents_update_paths(
    state: State<'_, AppState>,
    update: AgentPathUpdate,
) -> Result<AgentView, String> {
    state.run(|hub| hub.update_agent_paths(update))
}

#[tauri::command(rename_all = "snake_case")]
fn app_scan(state: State<'_, AppState>) -> Result<ScanReport, String> {
    state.run(|hub| hub.scan())
}

#[tauri::command(rename_all = "snake_case")]
fn app_check_changes(state: State<'_, AppState>) -> Result<ChangeCheck, String> {
    state.run(|hub| hub.check_changes())
}

// ---------------------------------------------------------------------------
// Skills
// ---------------------------------------------------------------------------

#[tauri::command(rename_all = "snake_case")]
fn skills_list(state: State<'_, AppState>) -> Result<Vec<Skill>, String> {
    state.run(|hub| hub.list_skills())
}

#[tauri::command(rename_all = "snake_case")]
fn skills_get(state: State<'_, AppState>, id: String) -> Result<SkillDetail, String> {
    state.run(|hub| hub.get_skill(&id))
}

#[tauri::command(rename_all = "snake_case")]
fn skills_import(
    state: State<'_, AppState>,
    request: ImportRequest,
) -> Result<ImportResult, String> {
    state.run(|hub| hub.import_skill(request))
}

#[tauri::command(rename_all = "snake_case")]
fn skills_import_scan(
    state: State<'_, AppState>,
    request: ScanImportRequest,
) -> Result<ScanImportResult, String> {
    state.run(|hub| hub.import_scan_skills(request))
}

#[tauri::command(rename_all = "snake_case")]
fn skills_plan_install(
    state: State<'_, AppState>,
    request: InstallRequest,
) -> Result<OperationPlan, String> {
    state.run(|hub| hub.plan_install(request))
}

#[tauri::command(rename_all = "snake_case")]
fn skills_plan_uninstall(
    state: State<'_, AppState>,
    request: UninstallRequest,
) -> Result<OperationPlan, String> {
    state.run(|hub| hub.plan_uninstall(request))
}

// ---------------------------------------------------------------------------
// Operations
// ---------------------------------------------------------------------------

#[tauri::command(rename_all = "snake_case")]
fn operations_apply(
    state: State<'_, AppState>,
    operation_id: String,
    force: bool,
) -> Result<OperationResult, String> {
    state.run(|hub| hub.apply_operation(&operation_id, force))
}

#[tauri::command(rename_all = "snake_case")]
fn operations_rollback(
    state: State<'_, AppState>,
    operation_id: String,
) -> Result<OperationResult, String> {
    state.run(|hub| hub.rollback_operation(&operation_id))
}

#[tauri::command(rename_all = "snake_case")]
fn operations_list(
    state: State<'_, AppState>,
    limit: Option<usize>,
) -> Result<Vec<OperationView>, String> {
    state.run(|hub| hub.list_operations(limit.unwrap_or(60)))
}

#[tauri::command(rename_all = "snake_case")]
fn operations_get(
    state: State<'_, AppState>,
    operation_id: String,
) -> Result<OperationView, String> {
    state.run(|hub| hub.get_operation(&operation_id))
}

// ---------------------------------------------------------------------------
// v3.1 approval / recovery / evidence IPC (unified ApiResult envelope)
// ---------------------------------------------------------------------------

/// Read-only preview of the immutable plan, its hash, expiry and journal.
#[tauri::command(rename_all = "snake_case")]
fn operations_preview(
    state: State<'_, AppState>,
    operation_id: String,
) -> ApiResult<OperationView> {
    state.run_api(|hub| hub.preview_operation(&operation_id))
}

/// Issue a one-time approval token bound to `plan_hash`. The token is returned
/// exactly once and is never persisted in clear text.
#[tauri::command(rename_all = "snake_case")]
fn operations_approve(
    state: State<'_, AppState>,
    operation_id: String,
    plan_hash: String,
) -> ApiResult<ApprovalGrant> {
    state.run_api(|hub| hub.approve_operation_as(CallerRole::Gui, &operation_id, &plan_hash))
}

/// Apply an approved operation. The bearer token is only passed through; the
/// UI must keep it in memory and must never log or store it.
#[tauri::command(rename_all = "snake_case")]
fn operations_apply_approved(
    state: State<'_, AppState>,
    operation_id: String,
    approval_token: String,
    idempotency_key: Option<String>,
) -> ApiResult<OperationResult> {
    state.run_api(|hub| {
        hub.apply_operation_approved_as(
            CallerRole::Gui,
            &operation_id,
            &approval_token,
            idempotency_key.as_deref(),
        )
    })
}

/// Compensate a failed/partial operation. Targets changed by another program
/// are reported as `needs_manual_recovery` and are left untouched.
#[tauri::command(rename_all = "snake_case")]
fn operations_recover(
    state: State<'_, AppState>,
    operation_id: String,
) -> ApiResult<RecoveryReport> {
    state.run_api(|hub| hub.recover_operation(&operation_id))
}

/// Per-feature support state + evidence level for one agent instance.
#[tauri::command(rename_all = "snake_case")]
fn agents_inspect(state: State<'_, AppState>, agent_id: String) -> ApiResult<AgentInspection> {
    state.run_api(|hub| hub.agent_inspect(&agent_id))
}

/// `PRAGMA integrity_check` + `foreign_key_check` for the local database.
#[tauri::command(rename_all = "snake_case")]
fn app_integrity(state: State<'_, AppState>) -> ApiResult<IntegrityReport> {
    state.run_api(|hub| hub.integrity_report())
}

#[tauri::command(rename_all = "snake_case")]
fn snapshots_list(
    state: State<'_, AppState>,
    operation_id: Option<String>,
    limit: Option<usize>,
) -> Result<Vec<SnapshotView>, String> {
    state.run(|hub| match operation_id {
        Some(id) => hub.list_snapshots(&id),
        None => hub.list_snapshots_all(limit.unwrap_or(100)),
    })
}

#[tauri::command(rename_all = "snake_case")]
fn backups_create(state: State<'_, AppState>) -> Result<BackupResult, String> {
    state.run(|hub| hub.create_backup())
}

#[tauri::command(rename_all = "snake_case")]
fn backups_list(state: State<'_, AppState>) -> Result<Vec<BackupView>, String> {
    state.run(|hub| hub.list_backups())
}

#[tauri::command(rename_all = "snake_case")]
fn backups_restore(state: State<'_, AppState>, backup_id: String) -> ApiResult<RestoreResult> {
    state.run_api_mut(|hub| hub.restore_backup(&backup_id))
}

// ---------------------------------------------------------------------------
// MCP
// ---------------------------------------------------------------------------

#[tauri::command(rename_all = "snake_case")]
fn mcp_list(state: State<'_, AppState>) -> Result<Vec<McpServerView>, String> {
    state.run(|hub| hub.mcp_servers())
}

#[tauri::command(rename_all = "snake_case")]
fn mcp_discover(
    state: State<'_, AppState>,
    agent_ids: Option<Vec<String>>,
) -> Result<Vec<DiscoveredMcp>, String> {
    state.run(|hub| hub.mcp_discover(agent_ids))
}

#[tauri::command(rename_all = "snake_case")]
fn mcp_upsert(
    state: State<'_, AppState>,
    request: McpUpsertRequest,
) -> Result<McpServerView, String> {
    state.run(|hub| hub.mcp_upsert(request))
}

#[tauri::command(rename_all = "snake_case")]
fn mcp_import(
    state: State<'_, AppState>,
    request: McpImportRequest,
) -> Result<McpServerView, String> {
    state.run(|hub| hub.mcp_import(request))
}

#[tauri::command(rename_all = "snake_case")]
fn mcp_plan_distribute(
    state: State<'_, AppState>,
    request: McpDistributeRequest,
) -> Result<OperationPlan, String> {
    state.run(|hub| hub.mcp_plan_distribute(request))
}

#[tauri::command(rename_all = "snake_case")]
fn mcp_plan_remove(
    state: State<'_, AppState>,
    server_id: String,
    agent_ids: Vec<String>,
) -> Result<OperationPlan, String> {
    state.run(|hub| hub.mcp_plan_remove(&server_id, agent_ids))
}

#[tauri::command(rename_all = "snake_case")]
fn mcp_secret_states(
    state: State<'_, AppState>,
    server_id: String,
) -> Result<Vec<SecretState>, String> {
    state.run(|hub| hub.mcp_secret_states(&server_id))
}

#[tauri::command(rename_all = "snake_case")]
fn mcp_set_secret(
    state: State<'_, AppState>,
    server_id: String,
    key: String,
    value: String,
) -> Result<(), String> {
    state.run(|hub| hub.mcp_set_secret(&server_id, &key, &value))
}

#[tauri::command(rename_all = "snake_case")]
fn mcp_delete_secret(
    state: State<'_, AppState>,
    server_id: String,
    key: String,
) -> Result<(), String> {
    state.run(|hub| hub.mcp_delete_secret(&server_id, &key))
}

// ---------------------------------------------------------------------------
// Capability health, audits and validation evidence
// ---------------------------------------------------------------------------

#[tauri::command(rename_all = "snake_case")]
fn skills_audit(
    state: State<'_, AppState>,
    request: AuditRequest,
) -> Result<CapabilityAudit, String> {
    state.run(|hub| hub.audit_skill(request))
}

#[tauri::command(rename_all = "snake_case")]
fn skills_dependencies(
    state: State<'_, AppState>,
    request: AuditRequest,
) -> Result<DependencyReport, String> {
    state.run(|hub| hub.skill_dependencies(request))
}

#[tauri::command(rename_all = "snake_case")]
fn skills_audit_history(
    state: State<'_, AppState>,
    capability_id: String,
    limit: Option<usize>,
) -> Result<Vec<CapabilityAudit>, String> {
    state.run(|hub| hub.list_audits(&capability_id, limit.unwrap_or(30)))
}

#[tauri::command(rename_all = "snake_case")]
fn skills_preview_update(
    state: State<'_, AppState>,
    request: ImpactRequest,
) -> Result<UpdateImpact, String> {
    state.run(|hub| hub.preview_update(request))
}

#[tauri::command(rename_all = "snake_case")]
fn skills_health(
    state: State<'_, AppState>,
    capability_id: String,
) -> Result<CapabilityHealth, String> {
    state.run(|hub| hub.skill_health(&capability_id))
}

#[tauri::command(rename_all = "snake_case")]
fn health_overview(state: State<'_, AppState>) -> Result<HealthOverview, String> {
    state.run(|hub| hub.health_overview())
}

#[tauri::command(rename_all = "snake_case")]
fn validations_list(
    state: State<'_, AppState>,
    capability_id: String,
    limit: Option<usize>,
) -> Result<Vec<ValidationRun>, String> {
    state.run(|hub| hub.list_validations(&capability_id, limit.unwrap_or(100)))
}

#[tauri::command(rename_all = "snake_case")]
fn validations_record(
    state: State<'_, AppState>,
    request: ValidationRequest,
) -> Result<ValidationRun, String> {
    state.run(|hub| hub.record_validation(request))
}

#[tauri::command(rename_all = "snake_case")]
fn agent_health(
    state: State<'_, AppState>,
    record: bool,
) -> Result<AgentHealthReport, String> {
    state.run(|hub| hub.agent_health_report(record))
}

// Cross-agent collaboration: handoff notes stored in a registered project.
#[tauri::command(rename_all = "snake_case")]
fn handoff_list(
    state: State<'_, AppState>,
    project: String,
    filter: Option<HandoffListFilter>,
) -> ApiResult<Vec<HandoffSummary>> {
    state.run_api(|hub| match filter {
        Some(filter) => hub.handoff_list_filtered(&project, &filter),
        None => hub.handoff_list(&project),
    })
}

#[tauri::command(rename_all = "snake_case")]
fn handoff_read(
    state: State<'_, AppState>,
    project: String,
    id: String,
) -> ApiResult<Handoff> {
    state.run_api(|hub| hub.handoff_read(&project, &id))
}

#[tauri::command(rename_all = "snake_case")]
fn handoff_write(
    state: State<'_, AppState>,
    project: String,
    request: HandoffWriteRequest,
) -> ApiResult<Handoff> {
    state.run_api(|hub| hub.handoff_write(&project, request))
}

// ---------------------------------------------------------------------------
// Plugins & profiles
// ---------------------------------------------------------------------------

#[tauri::command(rename_all = "snake_case")]
fn plugins_sync(state: State<'_, AppState>) -> Result<Vec<PluginRecordView>, String> {
    state.run(|hub| hub.sync_plugins())
}

#[tauri::command(rename_all = "snake_case")]
fn profiles_list(state: State<'_, AppState>) -> Result<Vec<ProfileView>, String> {
    state.run(|hub| hub.list_profiles())
}

#[tauri::command(rename_all = "snake_case")]
fn profiles_upsert(
    state: State<'_, AppState>,
    request: ProfileUpsertRequest,
) -> Result<ProfileView, String> {
    state.run(|hub| hub.upsert_profile(request))
}

#[tauri::command(rename_all = "snake_case")]
fn profiles_delete(state: State<'_, AppState>, id: String) -> Result<(), String> {
    state.run(|hub| hub.delete_profile(&id))
}

#[tauri::command(rename_all = "snake_case")]
fn profiles_plan_apply(
    state: State<'_, AppState>,
    profile_id: String,
) -> Result<OperationPlan, String> {
    state.run(|hub| hub.plan_profile_apply(&profile_id))
}

// ---------------------------------------------------------------------------
// My AI Stack (M1-B) — thin wrappers over the frozen core service surface.
// Every command keeps the v3.1 `ApiResult<T>` envelope; validation, locking,
// audit and error classification stay entirely in `agenthub-core` (single
// engine, dual frontends). Writes are direct per D-1; no operations are
// created, no Agent directories are touched.
// ---------------------------------------------------------------------------

#[tauri::command(rename_all = "snake_case")]
fn stack_list(state: State<'_, AppState>) -> ApiResult<Vec<StackItemView>> {
    state.run_api(|hub| hub.stack_items())
}

#[tauri::command(rename_all = "snake_case")]
fn stack_get(state: State<'_, AppState>, id: String) -> ApiResult<StackItemDetail> {
    state.run_api(|hub| hub.stack_item_detail(&id))
}

#[tauri::command(rename_all = "snake_case")]
fn stack_upsert_item(
    state: State<'_, AppState>,
    request: StackItemUpsert,
) -> ApiResult<StackItemView> {
    state.run_api(|hub| hub.stack_upsert_item(request))
}

#[tauri::command(rename_all = "snake_case")]
fn stack_confirm_item(state: State<'_, AppState>, id: String) -> ApiResult<StackItemView> {
    state.run_api(|hub| hub.stack_confirm_item(&id))
}

#[tauri::command(rename_all = "snake_case")]
fn stack_merge_items(
    state: State<'_, AppState>,
    child_id: String,
    into_id: String,
) -> ApiResult<StackItemView> {
    state.run_api(|hub| hub.stack_merge_items(&child_id, &into_id))
}

#[tauri::command(rename_all = "snake_case")]
fn stack_unmerge_item(state: State<'_, AppState>, id: String) -> ApiResult<StackItemView> {
    state.run_api(|hub| hub.stack_unmerge_item(&id))
}

#[tauri::command(rename_all = "snake_case")]
fn stack_delete_item(state: State<'_, AppState>, id: String) -> ApiResult<()> {
    state.run_api(|hub| hub.stack_delete_item(&id))
}

#[tauri::command(rename_all = "snake_case")]
fn stack_refresh_detections(state: State<'_, AppState>) -> ApiResult<StackRefreshReport> {
    state.run_api(|hub| hub.stack_refresh_detections())
}

#[tauri::command(rename_all = "snake_case")]
fn subscription_upsert(
    state: State<'_, AppState>,
    request: SubscriptionUpsert,
) -> ApiResult<SubscriptionView> {
    state.run_api(|hub| hub.subscription_upsert(request))
}

#[tauri::command(rename_all = "snake_case")]
fn subscription_delete(state: State<'_, AppState>, id: String) -> ApiResult<()> {
    state.run_api(|hub| hub.subscription_delete(&id))
}

#[tauri::command(rename_all = "snake_case")]
fn spending_overview(state: State<'_, AppState>) -> ApiResult<SpendingOverview> {
    state.run_api(|hub| hub.spending_overview())
}

// Cost Optimizer (M2-B): read-only report and simulation, plus the shared
// settings store used by both the GUI and the CLI.
#[tauri::command(rename_all = "snake_case")]
fn optimizer_report(state: State<'_, AppState>) -> ApiResult<OptimizerReport> {
    state.run_api(|hub| hub.optimizer_report())
}

#[tauri::command(rename_all = "snake_case")]
fn optimizer_settings(state: State<'_, AppState>) -> ApiResult<OptimizerSettings> {
    state.run_api(|hub| hub.optimizer_settings())
}

#[tauri::command(rename_all = "snake_case")]
fn optimizer_update_settings(
    state: State<'_, AppState>,
    cost_thresholds_minor: Option<std::collections::BTreeMap<String, i64>>,
    renewal_window_days: Option<Option<i64>>,
) -> ApiResult<OptimizerSettings> {
    state.run_api(|hub| {
        hub.update_optimizer_settings(cost_thresholds_minor, renewal_window_days)
    })
}

#[tauri::command(rename_all = "snake_case")]
fn optimizer_simulate(
    state: State<'_, AppState>,
    actions: Vec<ScenarioAction>,
) -> ApiResult<OptimizerScenarioResult> {
    state.run_api(|hub| {
        hub.optimizer_simulate(
            actions,
            agenthub_core::optimizer::OptimizerConfig::default(),
        )
    })
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let state = AppState::new();
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .manage(state)
        .invoke_handler(tauri::generate_handler![
            app_bootstrap,
            app_dashboard,
            app_settings,
            app_update_settings,
            app_mark_initialized,
            app_doctor,
            app_project_roots,
            app_set_project_roots,
            agents_list,
            agents_update_paths,
            app_scan,
            app_check_changes,
            skills_list,
            skills_get,
            skills_import,
            skills_import_scan,
            skills_plan_install,
            skills_plan_uninstall,
            skills_audit,
            skills_dependencies,
            skills_audit_history,
            skills_preview_update,
            skills_health,
            health_overview,
            validations_list,
            validations_record,
            agent_health,
            handoff_list,
            handoff_read,
            handoff_write,
            operations_apply,
            operations_rollback,
            operations_list,
            operations_get,
            operations_preview,
            operations_approve,
            operations_apply_approved,
            operations_recover,
            agents_inspect,
            app_integrity,
            snapshots_list,
            backups_create,
            backups_list,
            backups_restore,
            mcp_list,
            mcp_discover,
            mcp_upsert,
            mcp_import,
            mcp_plan_distribute,
            mcp_plan_remove,
            mcp_secret_states,
            mcp_set_secret,
            mcp_delete_secret,
            plugins_sync,
            profiles_list,
            profiles_upsert,
            profiles_delete,
            profiles_plan_apply,
            stack_list,
            stack_get,
            stack_upsert_item,
            stack_confirm_item,
            stack_merge_items,
            stack_unmerge_item,
            stack_delete_item,
            stack_refresh_detections,
            subscription_upsert,
            subscription_delete,
            spending_overview,
            optimizer_report,
            optimizer_settings,
            optimizer_update_settings,
            optimizer_simulate
        ])
        .run(tauri::generate_context!())
        .expect("error while running AgentHub");
}
