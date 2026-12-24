//! Public data model shared by the desktop UI, the CLI and the core engine.
//!
//! All structures serialized to the frontend use camelCase field names; enum
//! variants use snake_case strings so they are stable across languages.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

// ---------------------------------------------------------------------------
// Common enums
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    Global,
    Project,
    Custom,
}

impl Default for Scope {
    fn default() -> Self {
        Scope::Global
    }
}

impl Scope {
    pub fn as_str(self) -> &'static str {
        match self {
            Scope::Global => "global",
            Scope::Project => "project",
            Scope::Custom => "custom",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InstallStrategy {
    Symlink,
    Copy,
}

impl InstallStrategy {
    pub fn as_str(self) -> &'static str {
        match self {
            InstallStrategy::Symlink => "symlink",
            InstallStrategy::Copy => "copy",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CapabilityKind {
    Skill,
    Mcp,
    Plugin,
}

impl CapabilityKind {
    pub fn as_str(self) -> &'static str {
        match self {
            CapabilityKind::Skill => "skill",
            CapabilityKind::Mcp => "mcp",
            CapabilityKind::Plugin => "plugin",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentStatus {
    Installed,
    NotInstalled,
    Unsupported,
    VerificationRequired,
    Error,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SymlinkSupport {
    Supported,
    Unsupported,
    Unverified,
}

/// Capability level an adapter declares for an agent.
///
/// L0 detect only · L1 read/scan skills · L2 deploy skills · L3 MCP config ·
/// L4 verified on a real host (capability + evidence). A higher level implies
/// the previous one; MCP absence is reported separately by `mcp_targets`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum SupportLevel {
    #[serde(rename = "l0")]
    L0,
    #[serde(rename = "l1")]
    L1,
    #[serde(rename = "l2")]
    L2,
    #[serde(rename = "l3")]
    L3,
    #[serde(rename = "l4")]
    L4,
}

impl SupportLevel {
    pub fn as_str(self) -> &'static str {
        match self {
            SupportLevel::L0 => "l0",
            SupportLevel::L1 => "l1",
            SupportLevel::L2 => "l2",
            SupportLevel::L3 => "l3",
            SupportLevel::L4 => "l4",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PluginSupport {
    NativeManaged,
    FileManaged,
    DiscoveryOnly,
    ManualOnly,
    Unsupported,
    Unverified,
}

impl PluginSupport {
    pub fn as_str(self) -> &'static str {
        match self {
            PluginSupport::NativeManaged => "native_managed",
            PluginSupport::FileManaged => "file_managed",
            PluginSupport::DiscoveryOnly => "discovery_only",
            PluginSupport::ManualOnly => "manual_only",
            PluginSupport::Unsupported => "unsupported",
            PluginSupport::Unverified => "unverified",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InstallationState {
    Installed,
    Disabled,
    Missing,
    Conflict,
    Error,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OperationKind {
    Import,
    Install,
    Uninstall,
    Update,
    Sync,
    McpImport,
    McpDistribute,
    McpRemove,
    ProfileApply,
    Rollback,
    Backup,
    Scan,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OperationStatus {
    Planned,
    Running,
    Success,
    Partial,
    Failed,
    RolledBack,
    /// v3.1: an external modification prevented automatic compensation.
    NeedsManualRecovery,
    /// v3.1: a recovery run restored the affected targets.
    Recovered,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlanAction {
    Create,
    Replace,
    Noop,
    Conflict,
    Blocked,
    Remove,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum McpTransport {
    Stdio,
    Http,
    Sse,
    StreamableHttp,
}

impl McpTransport {
    pub fn as_str(self) -> &'static str {
        match self {
            McpTransport::Stdio => "stdio",
            McpTransport::Http => "http",
            McpTransport::Sse => "sse",
            McpTransport::StreamableHttp => "streamable_http",
        }
    }
}

// ---------------------------------------------------------------------------
// Agents
// ---------------------------------------------------------------------------

/// Persisted agent registration. The adapter id determines behaviour; paths can
/// be overridden by the user when an agent is installed in a non-standard place.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentRecord {
    pub id: String,
    pub key: String,
    pub name: String,
    pub vendor: String,
    pub adapter_id: String,
    pub app_path: Option<String>,
    pub home_path: Option<String>,
    pub custom_skill_roots: Vec<String>,
    pub notes: Vec<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkillRoot {
    pub path: String,
    pub scope: Scope,
    pub source: String,
    pub exists: bool,
    pub writable: bool,
    pub skill_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpTarget {
    pub path: String,
    pub format: String,
    pub scope: Scope,
    pub exists: bool,
    pub writable: bool,
    pub transports: Vec<McpTransport>,
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentView {
    pub id: String,
    pub key: String,
    pub name: String,
    pub vendor: String,
    pub adapter_id: String,
    pub status: AgentStatus,
    pub app_path: Option<String>,
    pub home_path: Option<String>,
    /// User-added skill roots (project folders or custom locations).
    pub custom_skill_roots: Vec<String>,
    pub detected_at: Option<String>,
    pub last_scan_at: Option<String>,
    pub skill_roots: Vec<SkillRoot>,
    pub mcp_targets: Vec<McpTarget>,
    pub plugin_support: PluginSupport,
    pub symlink_support: SymlinkSupport,
    /// Declared support level (L0–L4) for this adapter.
    pub support_level: SupportLevel,
    pub notes: Vec<String>,
    pub skill_count: usize,
    pub installed_skill_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentSummary {
    pub id: String,
    pub key: String,
    pub name: String,
    pub vendor: String,
    pub status: AgentStatus,
    pub skill_count: usize,
    pub installed_skill_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentPathUpdate {
    pub agent_id: String,
    pub app_path: Option<String>,
    pub home_path: Option<String>,
    pub custom_skill_roots: Vec<String>,
}

// ---------------------------------------------------------------------------
// Skills / capability registry
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceInfo {
    pub id: String,
    pub source_type: String,
    pub uri: String,
    pub reference: Option<String>,
    pub imported_at: String,
    pub last_checked_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CapabilityVersion {
    pub id: String,
    pub capability_id: String,
    pub version_label: String,
    pub content_hash: String,
    pub storage_path: String,
    pub size_bytes: i64,
    pub file_count: i64,
    pub notes: Option<String>,
    pub created_at: String,
    pub is_current: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileEntry {
    pub path: String,
    pub size_bytes: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Skill {
    pub id: String,
    pub slug: String,
    pub name: String,
    pub description: String,
    pub version: String,
    pub content_hash: String,
    pub tags: Vec<String>,
    pub license: Option<String>,
    pub source: Option<SourceInfo>,
    pub current_version_id: String,
    pub size_bytes: i64,
    pub file_count: i64,
    pub created_at: String,
    pub updated_at: String,
    pub installations: Vec<InstallationView>,
    pub update_available: bool,
    pub drift_count: usize,
    pub conflict: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkillDetail {
    pub skill: Skill,
    pub versions: Vec<CapabilityVersion>,
    pub files: Vec<FileEntry>,
    pub skill_md: String,
    pub manifest: serde_json::Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InstallationView {
    pub id: String,
    pub capability_id: String,
    pub version_id: String,
    pub version_label: String,
    pub agent_id: String,
    pub agent_key: String,
    pub agent_name: String,
    pub scope: Scope,
    pub strategy: InstallStrategy,
    pub target_path: String,
    pub state: InstallationState,
    pub content_hash: Option<String>,
    pub installed_at: String,
    pub verified_at: Option<String>,
    pub last_check_at: Option<String>,
    /// True when the deployed content no longer matches the recorded version.
    pub drift: bool,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportRequest {
    pub source: ImportSource,
    pub skill_path: Option<String>,
    pub version_label: Option<String>,
    pub notes: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ImportSource {
    Folder { path: String },
    Archive { path: String },
    SkillMd { path: String },
    Git { url: String, reference: Option<String> },
    AgentDir { agent_id: String, path: String },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportResult {
    pub skill: Skill,
    pub version: CapabilityVersion,
    pub created: bool,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InstallRequest {
    pub capability_id: String,
    pub version_id: Option<String>,
    pub agent_ids: Vec<String>,
    pub strategy: Option<InstallStrategy>,
    pub force: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UninstallRequest {
    pub installation_ids: Vec<String>,
    pub force: bool,
}

// ---------------------------------------------------------------------------
// Discovery / scanning
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiscoveredSkill {
    pub name: String,
    pub slug: String,
    pub description: String,
    pub version: Option<String>,
    pub path: String,
    pub root: String,
    /// Source classification of the root (adapter/project/custom/builtin/
    /// marketplace/workspace/connector/shared); empty for older scan payloads.
    #[serde(default)]
    pub root_source: String,
    pub scope: Scope,
    pub agent_key: Option<String>,
    pub content_hash: String,
    pub file_count: i64,
    pub size_bytes: i64,
    pub valid: bool,
    pub issues: Vec<String>,
    pub library_skill_id: Option<String>,
    pub library_version_id: Option<String>,
    pub in_sync: bool,
    pub conflict: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RootScan {
    pub path: String,
    pub scope: Scope,
    pub exists: bool,
    pub discovered: usize,
    pub invalid: usize,
    pub errors: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentScan {
    pub agent_id: String,
    pub agent_key: String,
    pub agent_name: String,
    pub status: AgentStatus,
    pub roots: Vec<RootScan>,
    pub skills: Vec<DiscoveredSkill>,
    pub errors: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanReport {
    pub scanned_at: String,
    pub agents: Vec<AgentScan>,
    pub total_skills: usize,
    pub duplicates: usize,
    pub conflicts: usize,
    pub invalid: usize,
    pub warnings: Vec<String>,
}

// ---------------------------------------------------------------------------
// MCP
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpServerView {
    pub id: String,
    pub name: String,
    pub description: String,
    pub transport: McpTransport,
    pub command: Option<String>,
    pub args: Vec<String>,
    pub url: Option<String>,
    pub headers: BTreeMap<String, String>,
    pub env_keys: Vec<String>,
    pub credential_refs: Vec<String>,
    pub created_at: String,
    pub updated_at: String,
    pub distributions: Vec<McpDistribution>,
    pub issues: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpDistribution {
    pub installation_id: Option<String>,
    pub agent_id: String,
    pub agent_key: String,
    pub agent_name: String,
    pub target_path: String,
    pub config_key: String,
    pub state: InstallationState,
    pub content_hash: Option<String>,
    pub installed_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpUpsertRequest {
    pub id: Option<String>,
    pub name: String,
    pub description: Option<String>,
    pub transport: McpTransport,
    pub command: Option<String>,
    pub args: Vec<String>,
    pub url: Option<String>,
    pub headers: BTreeMap<String, String>,
    pub env_keys: Vec<String>,
    pub credential_refs: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpDistributeRequest {
    pub server_id: String,
    pub agent_ids: Vec<String>,
    pub force: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpDiscoverRequest {
    pub agent_ids: Option<Vec<String>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiscoveredMcp {
    pub name: String,
    pub agent_id: String,
    pub agent_key: String,
    pub agent_name: String,
    pub target_path: String,
    pub format: String,
    pub transport: McpTransport,
    pub command: Option<String>,
    pub args: Vec<String>,
    pub url: Option<String>,
    pub headers: BTreeMap<String, String>,
    pub env_keys: Vec<String>,
    pub raw: serde_json::Value,
    pub issues: Vec<String>,
    pub already_known: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpImportRequest {
    pub agent_id: String,
    pub target_path: String,
    pub name: String,
}

// ---------------------------------------------------------------------------
// Plugins
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginRecordView {
    pub id: String,
    pub agent_id: String,
    pub agent_key: String,
    pub agent_name: String,
    pub name: String,
    pub version: Option<String>,
    pub source: Option<String>,
    pub install_state: String,
    pub managed_by: PluginSupport,
    pub permissions: Vec<String>,
    pub official_url: Option<String>,
    pub discovered_path: Option<String>,
    pub notes: Vec<String>,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiscoveredPlugin {
    pub agent_id: String,
    pub agent_key: String,
    pub agent_name: String,
    pub name: String,
    pub version: Option<String>,
    pub source: Option<String>,
    pub install_state: String,
    pub permissions: Vec<String>,
    pub official_url: Option<String>,
    pub discovered_path: Option<String>,
    pub notes: Vec<String>,
}

// ---------------------------------------------------------------------------
// Profiles
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProfileItemView {
    pub capability_id: String,
    pub kind: CapabilityKind,
    pub name: String,
    pub description: String,
    pub enabled: bool,
    pub target_agent_keys: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProfileView {
    pub id: String,
    pub name: String,
    pub description: String,
    pub is_builtin: bool,
    pub items: Vec<ProfileItemView>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProfileUpsertRequest {
    pub id: Option<String>,
    pub name: String,
    pub description: Option<String>,
    pub items: Vec<ProfileItemInput>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProfileItemInput {
    pub capability_id: String,
    pub enabled: bool,
    pub target_agent_keys: Vec<String>,
}

// ---------------------------------------------------------------------------
// Operations, plans and snapshots
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanItem {
    pub id: String,
    pub capability_id: Option<String>,
    pub capability_name: String,
    pub version_id: Option<String>,
    pub version_label: Option<String>,
    pub agent_id: String,
    pub agent_key: String,
    pub agent_name: String,
    pub install_kind: String,
    pub action: PlanAction,
    pub strategy: InstallStrategy,
    pub target_path: String,
    pub source_path: Option<String>,
    pub current_hash: Option<String>,
    pub desired_hash: Option<String>,
    pub config_key: Option<String>,
    /// Installation scope (global / project / custom root).
    #[serde(default)]
    pub scope: Scope,
    /// Format of the target configuration file (MCP items only).
    pub target_format: Option<String>,
    /// Canonical JSON payload of the managed entry (MCP items only).
    pub payload: Option<serde_json::Value>,
    pub warnings: Vec<String>,
    pub requires_restart: bool,
    pub diff: Option<String>,
    /// Serialized previous installation row (used to restore DB state on rollback).
    pub previous_installation: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanSummary {
    pub create: usize,
    pub replace: usize,
    pub remove: usize,
    pub noop: usize,
    pub conflict: usize,
    pub blocked: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperationPlan {
    pub operation_id: String,
    pub kind: OperationKind,
    pub dry_run: bool,
    pub items: Vec<PlanItem>,
    pub warnings: Vec<String>,
    pub requires_restart_agents: Vec<String>,
    pub requires_confirmation: bool,
    pub summary: PlanSummary,
    pub created_at: String,
    /// v3.1: SHA-256 of the canonical plan payload. Approval is bound to it.
    #[serde(default)]
    pub plan_hash: String,
    /// v3.1: ISO timestamp after which an approval must be re-issued.
    #[serde(default)]
    pub expires_at: String,
    /// v3.1: `none` / `approved` / `expired`.
    #[serde(default = "default_approval_state")]
    pub approval_state: String,
}

fn default_approval_state() -> String {
    "none".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ItemResult {
    pub plan_item_id: String,
    pub agent_key: String,
    pub target_path: String,
    pub status: String,
    pub message: String,
    pub backup_path: Option<String>,
    pub installation_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperationResult {
    pub operation_id: String,
    pub status: OperationStatus,
    pub items: Vec<ItemResult>,
    pub diagnostics: Vec<String>,
    pub finished_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperationView {
    pub id: String,
    pub kind: OperationKind,
    pub status: OperationStatus,
    pub dry_run: bool,
    pub actor: String,
    pub summary: String,
    pub error: Option<String>,
    pub rollback_of: Option<String>,
    pub started_at: String,
    pub finished_at: Option<String>,
    pub item_count: usize,
    pub plan: Option<OperationPlan>,
    pub result: Option<OperationResult>,
    pub can_rollback: bool,
    /// v3.1 approval surface.
    #[serde(default)]
    pub plan_hash: Option<String>,
    #[serde(default)]
    pub expires_at: Option<String>,
    #[serde(default)]
    pub approval_state: String,
    #[serde(default)]
    pub approved_at: Option<String>,
    /// Actor label that granted the approval (`local-user(cli|gui)`).
    #[serde(default)]
    pub approved_by: Option<String>,
    #[serde(default)]
    pub recovery_state: Option<String>,
    #[serde(default)]
    pub steps: Vec<OperationStepView>,
}

/// `PRAGMA integrity_check` + `foreign_key_check` result.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IntegrityReport {
    pub ok: bool,
    pub schema_version: i64,
    pub details: Vec<String>,
}

/// A single durable journal entry for a target touched by an operation.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperationStepView {
    pub id: String,
    pub operation_id: String,
    pub sequence_no: i64,
    pub target_path: String,
    pub before_hash: Option<String>,
    pub after_hash: Option<String>,
    pub snapshot_ref: Option<String>,
    pub state: String,
    pub error_code: Option<String>,
    pub started_at: String,
    pub finished_at: Option<String>,
}

/// Which local surface (or future non-local entry point) issued an approval
/// or apply request. Only local trusted surfaces may approve or redeem a
/// plan; `Mcp` / `Remote` are denied by default.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CallerRole {
    Local,
    Cli,
    Gui,
    Mcp,
    Remote,
}

impl CallerRole {
    pub fn as_str(self) -> &'static str {
        match self {
            CallerRole::Local => "local",
            CallerRole::Cli => "cli",
            CallerRole::Gui => "gui",
            CallerRole::Mcp => "mcp",
            CallerRole::Remote => "remote",
        }
    }

    /// Only local user surfaces may approve or apply a plan.
    pub fn is_trusted_local(self) -> bool {
        matches!(self, CallerRole::Local | CallerRole::Cli | CallerRole::Gui)
    }

    /// Label recorded in `operations.approved_by` and audit events.
    pub fn actor_label(self) -> &'static str {
        match self {
            CallerRole::Local => "local-user",
            CallerRole::Cli => "local-user(cli)",
            CallerRole::Gui => "local-user(gui)",
            CallerRole::Mcp => "mcp-caller",
            CallerRole::Remote => "remote-caller",
        }
    }
}

/// One-time approval grant returned by `operations_approve`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApprovalGrant {
    pub operation_id: String,
    pub plan_hash: String,
    pub approval_token: String,
    pub approved_at: String,
    pub expires_at: String,
    /// Which surface approved the plan; non-local roles are refused.
    pub caller_role: CallerRole,
}

/// v3.1 per-agent feature evidence. `support_state` and `evidence_level` are
/// deliberately separate: support answers "is it possible" while evidence
/// answers "how strongly do we know".
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AdapterEvidenceView {
    pub id: String,
    pub agent_key: String,
    pub feature_key: String,
    pub support_state: String,
    pub evidence_level: String,
    pub source_url: Option<String>,
    pub tested_at: Option<String>,
    pub agent_version: Option<String>,
    pub adapter_version: String,
    pub notes: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentInspection {
    pub agent_id: String,
    pub agent_key: String,
    pub capabilities: Vec<AdapterEvidenceView>,
    pub inspected_at: String,
}

/// Result of `operations_recover`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecoveryReport {
    pub operation_id: String,
    pub status: String,
    pub items: Vec<ItemResult>,
    pub diagnostics: Vec<String>,
    pub finished_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SnapshotView {
    pub id: String,
    pub operation_id: String,
    pub kind: String,
    pub original_path: String,
    pub backup_path: String,
    pub existed: bool,
    pub hash_before: Option<String>,
    pub created_at: String,
}

// ---------------------------------------------------------------------------
// Dashboard / settings
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DashboardStats {
    pub agents_detected: usize,
    pub agents_total: usize,
    pub skills: usize,
    pub mcp_servers: usize,
    pub plugins: usize,
    pub installations: usize,
    pub pending_updates: usize,
    pub conflicts: usize,
    pub warnings: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Issue {
    pub severity: String,
    pub kind: String,
    pub title: String,
    pub detail: String,
    pub agent_key: Option<String>,
    pub capability_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Dashboard {
    pub stats: DashboardStats,
    pub agents: Vec<AgentSummary>,
    pub recent_operations: Vec<OperationView>,
    pub issues: Vec<Issue>,
    pub library_root: String,
    pub initialized: bool,
    pub last_scan_at: Option<String>,
    pub updates: Vec<Skill>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppSettings {
    pub library_root: String,
    pub default_strategy: InstallStrategy,
    pub language: String,
    pub theme: String,
    pub scan_on_startup: bool,
    pub git_import_enabled: bool,
    pub keychain_available: bool,
    pub database_path: String,
    pub app_version: String,
    pub initialized: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SettingsUpdate {
    pub library_root: Option<String>,
    pub default_strategy: Option<InstallStrategy>,
    pub language: Option<String>,
    pub theme: Option<String>,
    pub scan_on_startup: Option<bool>,
}

/// Result of `AgentHub::export_diagnostics`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiagnosticsExport {
    pub path: PathBuf,
    pub bytes: usize,
    pub generated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DoctorReport {
    pub ok: bool,
    pub checks: Vec<DoctorCheck>,
    pub version: String,
    pub home: String,
    pub library_root: String,
    pub database_path: String,
    pub agents: Vec<AgentDoctorCheck>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DoctorCheck {
    pub name: String,
    pub status: String,
    pub detail: String,
    pub hint: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentDoctorCheck {
    pub key: String,
    pub name: String,
    pub status: AgentStatus,
    pub install_evidence: Vec<String>,
    pub skill_roots: Vec<String>,
    pub mcp_targets: Vec<String>,
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChangeCheck {
    pub checked_at: String,
    pub drifted: Vec<InstallationView>,
    pub missing: Vec<InstallationView>,
    pub updates: Vec<Skill>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupResult {
    pub id: String,
    pub path: String,
    pub created_at: String,
    pub entries: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupView {
    pub id: String,
    pub path: String,
    pub created_at: String,
    pub size_bytes: i64,
}

/// Result of restoring a metadata snapshot. A safety backup of the state that
/// was replaced is always produced first.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RestoreResult {
    pub backup_id: String,
    pub restored_at: String,
    pub safety_backup_id: String,
    pub schema_version: i64,
    pub integrity_ok: bool,
    pub capability_count: i64,
}

// ---------------------------------------------------------------------------
// String conversions (database / CLI stable values)
// ---------------------------------------------------------------------------

impl OperationStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            OperationStatus::Planned => "planned",
            OperationStatus::Running => "running",
            OperationStatus::Success => "success",
            OperationStatus::Partial => "partial",
            OperationStatus::Failed => "failed",
            OperationStatus::RolledBack => "rolled_back",
            OperationStatus::NeedsManualRecovery => "needs_manual_recovery",
            OperationStatus::Recovered => "recovered",
        }
    }

    pub fn parse(value: &str) -> Self {
        match value {
            "planned" => OperationStatus::Planned,
            "running" => OperationStatus::Running,
            "success" => OperationStatus::Success,
            "partial" => OperationStatus::Partial,
            "rolled_back" => OperationStatus::RolledBack,
            "needs_manual_recovery" => OperationStatus::NeedsManualRecovery,
            "recovered" => OperationStatus::Recovered,
            _ => OperationStatus::Failed,
        }
    }
}

impl OperationKind {
    pub fn as_str(self) -> &'static str {
        match self {
            OperationKind::Import => "import",
            OperationKind::Install => "install",
            OperationKind::Uninstall => "uninstall",
            OperationKind::Update => "update",
            OperationKind::Sync => "sync",
            OperationKind::McpImport => "mcp_import",
            OperationKind::McpDistribute => "mcp_distribute",
            OperationKind::McpRemove => "mcp_remove",
            OperationKind::ProfileApply => "profile_apply",
            OperationKind::Rollback => "rollback",
            OperationKind::Backup => "backup",
            OperationKind::Scan => "scan",
        }
    }

    pub fn parse(value: &str) -> Self {
        match value {
            "import" => OperationKind::Import,
            "install" => OperationKind::Install,
            "uninstall" => OperationKind::Uninstall,
            "update" => OperationKind::Update,
            "sync" => OperationKind::Sync,
            "mcp_import" => OperationKind::McpImport,
            "mcp_distribute" => OperationKind::McpDistribute,
            "mcp_remove" => OperationKind::McpRemove,
            "profile_apply" => OperationKind::ProfileApply,
            "rollback" => OperationKind::Rollback,
            "backup" => OperationKind::Backup,
            _ => OperationKind::Scan,
        }
    }
}

impl PlanAction {
    pub fn as_str(self) -> &'static str {
        match self {
            PlanAction::Create => "create",
            PlanAction::Replace => "replace",
            PlanAction::Noop => "noop",
            PlanAction::Conflict => "conflict",
            PlanAction::Blocked => "blocked",
            PlanAction::Remove => "remove",
        }
    }

    pub fn parse(value: &str) -> Self {
        match value {
            "create" => PlanAction::Create,
            "replace" => PlanAction::Replace,
            "noop" => PlanAction::Noop,
            "conflict" => PlanAction::Conflict,
            "remove" => PlanAction::Remove,
            _ => PlanAction::Blocked,
        }
    }
}

impl InstallationState {
    pub fn as_str(self) -> &'static str {
        match self {
            InstallationState::Installed => "installed",
            InstallationState::Disabled => "disabled",
            InstallationState::Missing => "missing",
            InstallationState::Conflict => "conflict",
            InstallationState::Error => "error",
        }
    }

    pub fn parse(value: &str) -> Self {
        match value {
            "installed" => InstallationState::Installed,
            "disabled" => InstallationState::Disabled,
            "missing" => InstallationState::Missing,
            "conflict" => InstallationState::Conflict,
            _ => InstallationState::Error,
        }
    }
}

impl Scope {
    pub fn parse(value: &str) -> Self {
        match value {
            "project" => Scope::Project,
            "custom" => Scope::Custom,
            _ => Scope::Global,
        }
    }
}

impl InstallStrategy {
    pub fn parse(value: &str) -> Self {
        match value {
            "symlink" => InstallStrategy::Symlink,
            _ => InstallStrategy::Copy,
        }
    }
}

impl McpTransport {
    pub fn parse(value: &str) -> Self {
        match value {
            "http" => McpTransport::Http,
            "sse" => McpTransport::Sse,
            "streamable_http" => McpTransport::StreamableHttp,
            _ => McpTransport::Stdio,
        }
    }
}

impl CapabilityKind {
    pub fn parse(value: &str) -> Self {
        match value {
            "mcp" => CapabilityKind::Mcp,
            "plugin" => CapabilityKind::Plugin,
            _ => CapabilityKind::Skill,
        }
    }
}

impl PluginSupport {
    pub fn parse(value: &str) -> Self {
        match value {
            "native_managed" => PluginSupport::NativeManaged,
            "file_managed" => PluginSupport::FileManaged,
            "discovery_only" => PluginSupport::DiscoveryOnly,
            "manual_only" => PluginSupport::ManualOnly,
            "unsupported" => PluginSupport::Unsupported,
            _ => PluginSupport::Unverified,
        }
    }
}

// ---------------------------------------------------------------------------
// Bootstrap payload
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Bootstrap {
    pub settings: AppSettings,
    pub agents: Vec<AgentView>,
    pub platform: String,
    pub core_version: String,
    pub project_roots: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SecretState {
    pub key: String,
    pub present: bool,
}

// ---------------------------------------------------------------------------
// Capability health, audits, dependency diagnostics, validation evidence
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HealthState {
    Verified,
    Unverified,
    NeedsAttention,
    Failed,
    NotDeployed,
}

impl HealthState {
    pub fn as_str(self) -> &'static str {
        match self {
            HealthState::Verified => "verified",
            HealthState::Unverified => "unverified",
            HealthState::NeedsAttention => "needs_attention",
            HealthState::Failed => "failed",
            HealthState::NotDeployed => "not_deployed",
        }
    }

    pub fn parse(value: &str) -> Self {
        match value {
            "verified" => HealthState::Verified,
            "needs_attention" => HealthState::NeedsAttention,
            "failed" => HealthState::Failed,
            "not_deployed" => HealthState::NotDeployed,
            _ => HealthState::Unverified,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AuditFinding {
    /// Stable deterministic rule id, e.g. `script.pipe_to_shell`.
    pub id: String,
    /// info | low | medium | high | critical
    pub severity: String,
    /// spec | security | dependency | quality | compatibility
    pub category: String,
    pub title: String,
    pub detail: String,
    pub path: Option<String>,
    pub suggestion: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CapabilityAudit {
    pub id: String,
    pub capability_id: String,
    pub version_id: String,
    pub version_label: String,
    /// static | environment
    pub kind: String,
    /// pass | warn | fail | unknown
    pub status: String,
    /// low | medium | high | critical
    pub risk: String,
    pub summary: String,
    pub findings: Vec<AuditFinding>,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DependencyItem {
    pub name: String,
    /// runtime | binary | manifest | mcp | credential | package
    pub kind: String,
    pub required_version: Option<String>,
    pub found: Option<String>,
    /// ok | missing | warning | unknown
    pub status: String,
    pub detail: String,
    pub source_path: Option<String>,
    pub suggestion: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DependencyReport {
    pub capability_id: String,
    pub version_id: String,
    /// healthy | needs_attention | unknown
    pub status: String,
    pub risk: String,
    pub summary: String,
    pub items: Vec<DependencyItem>,
    pub checked_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileChange {
    pub path: String,
    /// added | removed | modified
    pub change: String,
    pub size_before: i64,
    pub size_after: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateImpact {
    pub id: String,
    pub capability_id: String,
    pub from_version_id: String,
    pub from_version_label: String,
    pub to_version_id: String,
    pub to_version_label: String,
    pub risk: String,
    pub summary: String,
    pub file_changes: Vec<FileChange>,
    /// e.g. docs_only, new_script, removed_script, new_network, new_dependency
    pub classes: Vec<String>,
    pub findings: Vec<AuditFinding>,
    pub affected_installation_count: usize,
    pub affected_agent_keys: Vec<String>,
    pub affected_project_roots: Vec<String>,
    pub requires_revalidation: bool,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ValidationRun {
    pub id: String,
    pub capability_id: String,
    pub version_id: String,
    pub version_label: String,
    pub agent_id: Option<String>,
    pub agent_key: Option<String>,
    pub agent_name: Option<String>,
    /// manual | static | environment | regression
    pub kind: String,
    /// passed | failed | needs_attention | unverified
    pub status: String,
    pub case_name: String,
    pub notes: String,
    pub evidence: String,
    pub actor: String,
    pub created_at: String,
    // -- cross-agent verification (L3 collaboration layer) ----------------
    /// Agent that produced the verification evidence (may differ from the
    /// target agent this validation is about).
    #[serde(default)]
    pub verifier_agent_id: Option<String>,
    #[serde(default)]
    pub verifier_agent_key: Option<String>,
    #[serde(default)]
    pub verifier_agent_name: Option<String>,
    /// Verifier agent version captured when the evidence was recorded.
    #[serde(default)]
    pub verifier_agent_version: Option<String>,
    /// implemented | reviewed | tested | verified
    #[serde(default = "default_verifier_role")]
    pub verifier_role: String,
    /// True when the verifier agent's version changed after the evidence was
    /// recorded (computed on read; never persisted).
    #[serde(default)]
    pub stale: bool,
}

fn default_verifier_role() -> String {
    "verified".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ValidationRequest {
    pub capability_id: String,
    pub version_id: Option<String>,
    pub agent_id: Option<String>,
    pub kind: Option<String>,
    /// passed | failed | needs_attention | unverified
    pub status: String,
    pub case_name: String,
    pub notes: Option<String>,
    pub evidence: Option<String>,
    /// Cross-agent verifier (optional). Omit for a human/agent-neutral check.
    #[serde(default)]
    pub verifier_agent_id: Option<String>,
    /// implemented | reviewed | tested | verified (defaults to verified).
    #[serde(default)]
    pub verifier_role: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CapabilityHealth {
    pub capability_id: String,
    pub slug: String,
    pub name: String,
    pub description: String,
    pub version_label: String,
    pub status: HealthState,
    pub reasons: Vec<String>,
    pub audit: Option<CapabilityAudit>,
    pub environment: Option<DependencyReport>,
    pub validations: Vec<ValidationRun>,
    pub installation_count: usize,
    pub agent_keys: Vec<String>,
    pub verified_agent_keys: Vec<String>,
    pub last_checked_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HealthSummary {
    pub total: usize,
    pub verified: usize,
    pub unverified: usize,
    pub needs_attention: usize,
    pub failed: usize,
    pub not_deployed: usize,
    pub last_checked_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HealthOverview {
    pub summary: HealthSummary,
    pub capabilities: Vec<CapabilityHealth>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentHealth {
    pub agent_id: String,
    pub agent_key: String,
    pub agent_name: String,
    pub status: AgentStatus,
    pub version: Option<String>,
    pub previous_version: Option<String>,
    pub version_changed: bool,
    pub version_changed_at: Option<String>,
    pub paths_ok: bool,
    /// Passed validation evidence recorded with this agent as verifier whose
    /// verifier version no longer matches the agent's current version.
    #[serde(default)]
    pub stale_validation_count: usize,
    pub notes: Vec<String>,
    pub checked_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentHealthReport {
    pub checked_at: String,
    pub agents: Vec<AgentHealth>,
}

/// A portable, file-backed handoff between two agents (L2 collaboration).
/// Stored under `<project>/.agenthub/handoffs/<id>.json` plus a rendered `.md`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Handoff {
    pub id: String,
    pub goal: String,
    /// in_progress | blocked | ready_for_review | done
    pub status: String,
    pub from_agent: String,
    pub to_agent: Option<String>,
    #[serde(default)]
    pub from_agent_version: Option<String>,
    /// Optional task-line label grouping handoffs that share one context.
    #[serde(default)]
    pub topic: Option<String>,
    /// Optional previous handoff id in the same task line.
    #[serde(default)]
    pub parent_id: Option<String>,
    #[serde(default)]
    pub done: Vec<String>,
    #[serde(default)]
    pub changed_files: Vec<String>,
    #[serde(default)]
    pub decisions: Vec<String>,
    #[serde(default)]
    pub open_questions: Vec<String>,
    #[serde(default)]
    pub next_steps: Vec<String>,
    #[serde(default)]
    pub verification: Vec<String>,
    pub created_at: String,
    pub updated_at: String,
}

/// Request to create (no `id`) or update (with `id`) a handoff record.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HandoffWriteRequest {
    #[serde(default)]
    pub id: Option<String>,
    pub goal: String,
    #[serde(default)]
    pub status: Option<String>,
    pub from_agent: String,
    #[serde(default)]
    pub to_agent: Option<String>,
    /// Task-line label; inherited from the parent handoff when omitted.
    #[serde(default)]
    pub topic: Option<String>,
    /// Previous handoff id in the same task line (must exist in the project).
    #[serde(default)]
    pub parent_id: Option<String>,
    #[serde(default)]
    pub done: Vec<String>,
    #[serde(default)]
    pub changed_files: Vec<String>,
    #[serde(default)]
    pub decisions: Vec<String>,
    #[serde(default)]
    pub open_questions: Vec<String>,
    #[serde(default)]
    pub next_steps: Vec<String>,
    #[serde(default)]
    pub verification: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HandoffSummary {
    pub id: String,
    pub goal: String,
    pub status: String,
    pub from_agent: String,
    pub to_agent: Option<String>,
    pub topic: Option<String>,
    pub parent_id: Option<String>,
    pub updated_at: String,
}

/// Optional filters for listing handoffs in a registered project.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HandoffListFilter {
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub from_agent: Option<String>,
    #[serde(default)]
    pub to_agent: Option<String>,
    #[serde(default)]
    pub topic: Option<String>,
    /// Case-insensitive substring over id, goal, topic and agent names.
    #[serde(default)]
    pub query: Option<String>,
    #[serde(default)]
    pub limit: Option<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AuditRequest {
    pub capability_id: String,
    pub version_id: Option<String>,
    pub kind: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImpactRequest {
    pub capability_id: String,
    pub from_version_id: Option<String>,
    pub to_version_id: String,
}


// ---------------------------------------------------------------------------
// Bulk import of previously discovered skills
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ScanImportRequest {
    /// Restrict to these agent ids; empty/None means every scanned agent.
    pub agent_ids: Option<Vec<String>>,
    /// Import only the discovered paths the user selected. None means all.
    pub paths: Option<Vec<String>>,
    /// Also adopt skills from read-only roots (built-in / marketplace /
    /// workspace / connector caches). Off by default.
    pub include_read_only_sources: bool,
    pub max_items: Option<usize>,
    /// Preview only: compute what would be imported without writing the library.
    #[serde(default)]
    pub dry_run: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanImportedItem {
    pub slug: String,
    pub name: String,
    pub version_label: String,
    pub agent_key: Option<String>,
    pub path: String,
    pub size_bytes: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanImportFailure {
    pub path: String,
    pub name: String,
    pub error: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanImportResult {
    pub imported: Vec<ScanImportedItem>,
    pub imported_count: usize,
    pub skipped_existing: usize,
    pub skipped_duplicate: usize,
    pub skipped_read_only: usize,
    pub skipped_limit: usize,
    pub failed: Vec<ScanImportFailure>,
    pub total_candidates: usize,
    pub finished_at: String,
}

// ---------------------------------------------------------------------------
// My AI Stack (M1-A): stack items, detections and subscription records.
// Views are camelCase per the v3.1 API contract; storage column names are
// snake_case and mapped explicitly in `db.rs`.
// ---------------------------------------------------------------------------

/// Detection lifecycle states derived from stack detections (DATA_MODEL §5
/// rules A/B/C). Stored as snake_case strings.
pub const DETECTION_STATE_INSTALLED: &str = "installed";
pub const DETECTION_STATE_NOT_INSTALLED: &str = "not_installed";
pub const DETECTION_STATE_UNKNOWN: &str = "unknown";

/// Billing types (frozen in M0): free | subscription | usage | hybrid | unknown.
pub const BILLING_TYPES: [&str; 5] = ["free", "subscription", "usage", "hybrid", "unknown"];
/// Subscription statuses (frozen in M0): active | paused | cancelled | expired | unknown.
pub const SUBSCRIPTION_STATUSES: [&str; 5] = ["active", "paused", "cancelled", "expired", "unknown"];
/// Foldable billing periods; `usage` and `unknown` are valid stored values but
/// never folded into cost aggregates.
pub const BILLING_PERIODS: [&str; 6] = [
    "monthly", "quarterly", "semiannual", "yearly", "usage", "unknown",
];

/// A tool in the user's AI stack: either a manual entry or one created from
/// local adapter detections. Detection facts and subscription facts live in
/// separate tables; this view derives the cross-table annotations only.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct StackItemView {
    pub id: String,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vendor: Option<String>,
    /// "detected" (created by stack refresh) or "manual" (created by the user).
    pub source: String,
    /// installed | not_installed | unknown — derived from detections only.
    pub detection_state: String,
    /// User confirmation flag: true once the user confirmed this entry.
    pub confirmed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_confirmed_at: Option<String>,
    /// registered | none — whether the item holds subscription records.
    pub subscription_state: String,
    /// Present when this item was merged into another item (idempotent,
    /// reversible link; subscription FKs never move on merge).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub merged_into: Option<String>,
    /// User-declared near-purpose group for Cost Optimizer R1 (opaque string).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub overlap_group: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    pub detection_count: i64,
    pub subscription_count: i64,
}

/// One adapter detection fact attached to a stack item. Rows are keyed by
/// `adapter_key` (unique) and UPSERTed on refresh, so the row identity is
/// stable across refreshes (P0-3).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct StackDetectionView {
    pub id: String,
    pub stack_item_id: String,
    pub adapter_key: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<String>,
    /// AgentStatus string observed by the adapter ("installed",
    /// "not_installed", "verification_required", "unsupported", "error").
    pub detected_status: String,
    /// Directory/file evidence strings. Quasi-personal data: local database
    /// only, never echoed to logs or diagnostics.
    pub evidence: Vec<String>,
    pub detected_at: String,
}

/// A subscription/cost record the user registered for a stack item. Amounts
/// are integer minor units; missing facts stay null (never zero).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SubscriptionView {
    pub id: String,
    pub stack_item_id: String,
    pub product_name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vendor: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plan_name: Option<String>,
    /// free | subscription | usage | hybrid | unknown
    pub billing_type: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub amount_minor: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub currency: Option<String>,
    /// monthly | quarterly | semiannual | yearly | usage | unknown
    #[serde(skip_serializing_if = "Option::is_none")]
    pub billing_period: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub started_on: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub renews_on: Option<String>,
    /// active | paused | cancelled | expired | unknown
    pub status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub info_source: Option<String>,
    /// System timestamp of the latest user save of this record.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_confirmed_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub superseded_by: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

/// Stack item plus its detection and subscription facts.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StackItemDetail {
    pub item: StackItemView,
    pub detections: Vec<StackDetectionView>,
    pub subscriptions: Vec<SubscriptionView>,
    /// Items merged into this one (children), folded into the group.
    pub merged_children: Vec<StackItemView>,
}

/// User-supplied payload for creating or renaming a stack item. `source` and
/// `detection_state` are system-owned and never settable here.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StackItemUpsert {
    /// None = create a manual item; Some = edit an existing item.
    #[serde(default)]
    pub id: Option<String>,
    pub name: String,
    #[serde(default)]
    pub vendor: Option<String>,
    #[serde(default)]
    pub overlap_group: Option<String>,
    #[serde(default)]
    pub notes: Option<String>,
}

/// User-supplied payload for registering or updating a subscription record.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubscriptionUpsert {
    /// None = create; Some = update (id must exist).
    #[serde(default)]
    pub id: Option<String>,
    pub stack_item_id: String,
    pub product_name: String,
    #[serde(default)]
    pub vendor: Option<String>,
    #[serde(default)]
    pub plan_name: Option<String>,
    /// free | subscription | usage | hybrid | unknown
    pub billing_type: String,
    #[serde(default)]
    pub amount_minor: Option<i64>,
    #[serde(default)]
    pub currency: Option<String>,
    #[serde(default)]
    pub billing_period: Option<String>,
    /// ISO date `YYYY-MM-DD`.
    #[serde(default)]
    pub started_on: Option<String>,
    /// ISO date `YYYY-MM-DD`.
    #[serde(default)]
    pub renews_on: Option<String>,
    /// active | paused | cancelled | expired | unknown
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub notes: Option<String>,
    #[serde(default)]
    pub info_source: Option<String>,
}

/// Report of one detection refresh run (idempotent by construction).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StackRefreshReport {
    pub detections_total: usize,
    /// Items created during this refresh (unconfirmed, source=detected).
    pub items_created: usize,
    /// Detections attached to an existing item instead of a new one.
    pub items_attached: usize,
    pub ran_at: String,
}

/// Per-currency cost aggregation. Figures are equivalents, not cash outflow.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct CurrencyBreakdown {
    pub currency: String,
    /// Sum of monthly equivalents of the group, rounded once from the exact
    /// annual total (DATA_MODEL §4 aggregation rule).
    pub monthly_equivalent_minor: i64,
    /// Exact sum of annual equivalents.
    pub annual_equivalent_minor: i64,
    /// Number of active foldable subscriptions in the group.
    pub subscription_count: i64,
    /// True when hybrid subscriptions contribute their known fixed fee here.
    pub hybrid_count: i64,
}

/// One subscription classified as incomplete for cost purposes, with the
/// reasons it could not be folded (never guessed away).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IncompleteItem {
    pub subscription: SubscriptionView,
    /// Reasons: "amount" | "currency" | "billing_period" | "billing_type"
    /// | "usage_not_foldable".
    pub missing: Vec<String>,
}

/// Status counts over all registered subscriptions.
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SubscriptionCounts {
    pub total: i64,
    pub active: i64,
    pub paused: i64,
    pub cancelled: i64,
    pub expired: i64,
    pub unknown: i64,
}

/// Spending overview (FR-3). All collections are derived on read; missing
/// information is surfaced, never filled with zeros or guesses.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpendingOverview {
    /// Per-currency equivalent totals. Currencies are never summed together.
    pub by_currency: Vec<CurrencyBreakdown>,
    /// Active subscriptions renewing within the window [today, today+N].
    pub upcoming_renewals: Vec<SubscriptionView>,
    /// Active subscriptions whose renews_on is unknown.
    pub renewals_unknown: Vec<SubscriptionView>,
    /// Active subscriptions whose renews_on is in the past.
    pub stale_renewals: Vec<SubscriptionView>,
    /// Active subscriptions with a registered renews_on beyond the window
    /// (known future renewals; distinct from unknown renewal dates).
    pub later_renewals: Vec<SubscriptionView>,
    /// Active subscriptions missing cost facts required for folding.
    pub incomplete: Vec<IncompleteItem>,
    /// Usage-billed subscriptions without bill data (not estimated).
    pub usage_without_bills: Vec<SubscriptionView>,
    pub counts: SubscriptionCounts,
    pub generated_at: String,
    /// Renewal look-ahead window in days (settings-backed from M2-A).
    pub upcoming_window_days: i64,
}
