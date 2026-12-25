//! External engine API v1: a stable, documented surface for other tools that
//! want to use AgentHub's transactional change engine without re-implementing
//! planning, approval binding, CAS, rollback or recovery.
//!
//! The same contract is exposed three ways:
//!
//! - as this Rust module (`AgentHub::engine_*` methods) for embedded callers;
//! - as `agenthub engine ... --json` on the CLI (the cross-language transport);
//! - indirectly to agents through `agenthub mcp serve`.
//!
//! Nothing here bypasses the existing service layer: requests only create
//! plans, and writes to Agent directories still require an explicit
//! plan-hash-bound approval and one-time token (`operations preview/approve/
//! apply`). Within API version 1 the envelope, error codes and lifecycle are
//! stable; additive fields are allowed, breaking changes bump
//! [`ENGINE_API_VERSION`].

use serde::{Deserialize, Serialize};

use crate::adapters::{all_adapters, AgentAdapter};
use crate::error::{Error, Result};
use crate::model::*;
use crate::ops::APPROVAL_TTL_MINUTES;
use crate::service::{AgentHub, APP_VERSION};

/// Contract identifier carried by every `engine info` response.
pub const ENGINE_CONTRACT: &str = "agenthub.engine";

/// Version of the external engine API (not the app/schema version).
pub const ENGINE_API_VERSION: &str = "1";

/// Machine-readable description of the engine contract, returned by
/// `agenthub engine info` and `AgentHub::engine_info()`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EngineInfo {
    pub contract: String,
    pub api_version: String,
    pub engine_version: String,
    pub schema_version: i64,
    pub home: String,
    pub data_dir: String,
    pub library_root: String,
    pub approval_ttl_minutes: i64,
    /// Caller roles allowed to approve/apply (audit labels, not credentials).
    pub trusted_caller_roles: Vec<String>,
    /// Caller roles rejected before any lock or disk access.
    pub denied_caller_roles: Vec<String>,
    pub transports: Vec<String>,
    pub operations: Vec<EngineOperation>,
    pub adapters: EngineAdapterSummary,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EngineOperation {
    /// Stable operation name (the logical API, e.g. `engine.request_skill`).
    pub name: String,
    /// CLI command that exposes the operation.
    pub cli: String,
    pub description: String,
    /// True when the operation writes the database, library or a target file.
    pub mutating: bool,
    /// True when the operation applies a previously approved plan and
    /// therefore needs the one-time approval token.
    pub requires_approval: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EngineAdapterSummary {
    pub total: usize,
    pub l4_verified: usize,
    pub verification_required: usize,
}

/// Request body for `engine request-skill`: import one skill source and create
/// a persisted install plan. Never touches Agent directories by itself.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EngineSkillRequest {
    pub source: ImportSource,
    pub skill_path: Option<String>,
    pub version_label: Option<String>,
    pub notes: Option<String>,
    /// Agent keys (e.g. `codex`) or ids.
    pub agents: Vec<String>,
    pub strategy: Option<InstallStrategy>,
    pub force: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EngineSkillPlan {
    pub imported: ImportResult,
    pub plan: OperationPlan,
}

/// Request body for `engine request-mcp`: create a distribution plan for an
/// existing MCP definition. The definition itself must already exist (created
/// through the GUI or the embedded `mcp_upsert` + `mcp_set_secret` API).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EngineMcpRequest {
    /// MCP server id or name.
    pub server: String,
    /// Agent keys (e.g. `codex`) or ids.
    pub agents: Vec<String>,
    pub force: bool,
}

/// Result of `engine rollback`: the pre-rollback operation view plus the
/// rollback result (which carries the rollback operation's own id).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EngineRollback {
    pub rolled_back_operation_id: String,
    pub operation: OperationView,
    pub result: OperationResult,
}

fn engine_operations() -> Vec<EngineOperation> {
    vec![
        EngineOperation {
            name: "engine.info".to_string(),
            cli: "agenthub engine info".to_string(),
            description: "Read contract version, schema version, approval policy and operation catalog.".to_string(),
            mutating: false,
            requires_approval: false,
        },
        EngineOperation {
            name: "engine.request_skill".to_string(),
            cli: "agenthub engine request-skill".to_string(),
            description: "Import a skill source into the library and create an install plan. Never writes Agent directories.".to_string(),
            mutating: true,
            requires_approval: false,
        },
        EngineOperation {
            name: "engine.request_mcp".to_string(),
            cli: "agenthub engine request-mcp".to_string(),
            description: "Create a distribution plan for an existing MCP definition. Never writes Agent directories.".to_string(),
            mutating: true,
            requires_approval: false,
        },
        EngineOperation {
            name: "operations.preview".to_string(),
            cli: "agenthub operations preview".to_string(),
            description: "Read a persisted plan, its planHash, approval state and journal.".to_string(),
            mutating: false,
            requires_approval: false,
        },
        EngineOperation {
            name: "operations.approve".to_string(),
            cli: "agenthub operations approve".to_string(),
            description: "Bind an approval to the exact planHash and issue a one-time token (15 minute TTL).".to_string(),
            mutating: true,
            requires_approval: false,
        },
        EngineOperation {
            name: "operations.apply".to_string(),
            cli: "agenthub operations apply".to_string(),
            description: "Apply an approved plan with its one-time token; CAS refuses externally modified targets.".to_string(),
            mutating: true,
            requires_approval: true,
        },
        EngineOperation {
            name: "operations.recover".to_string(),
            cli: "agenthub operations recover".to_string(),
            description: "Resume or compensate a failed/partial operation from its durable journal.".to_string(),
            mutating: true,
            requires_approval: false,
        },
        EngineOperation {
            name: "engine.rollback".to_string(),
            cli: "agenthub engine rollback".to_string(),
            description: "Roll back a successful/partial operation, refusing to overwrite external edits.".to_string(),
            mutating: true,
            requires_approval: false,
        },
    ]
}

impl AgentHub {
    /// Resolve agent keys or ids to ids, rejecting unknown or empty input with
    /// `InvalidInput` (the `INVALID_INPUT` / exit-code 3 mapping).
    pub fn resolve_agent_ids(&self, keys: &[String]) -> Result<Vec<String>> {
        let agents = self.list_agents()?;
        let mut ids: Vec<String> = Vec::new();
        let mut unknown: Vec<String> = Vec::new();
        for key in keys {
            let value = key.trim();
            if value.is_empty() {
                continue;
            }
            match agents.iter().find(|agent| agent.key == value || agent.id == value) {
                Some(agent) => {
                    if !ids.contains(&agent.id) {
                        ids.push(agent.id.clone());
                    }
                }
                None => unknown.push(value.to_string()),
            }
        }
        if !unknown.is_empty() {
            let available: Vec<&str> = agents.iter().map(|agent| agent.key.as_str()).collect();
            return Err(Error::invalid_input(format!(
                "unknown agent key(s): {}; available agents: {}",
                unknown.join(", "),
                available.join(", ")
            )));
        }
        if ids.is_empty() {
            return Err(Error::invalid_input("no agent keys were given"));
        }
        Ok(ids)
    }

    /// Inspect the engine contract without mutating any state.
    pub fn engine_info(&self) -> Result<EngineInfo> {
        let adapters: Vec<Box<dyn AgentAdapter>> = all_adapters();
        let total = adapters.len();
        let l4_verified = adapters
            .iter()
            .filter(|adapter| adapter.support_level() == SupportLevel::L4)
            .count();
        let verification_required = adapters
            .iter()
            .filter(|adapter| {
                adapter.detect(&self.config().home).status == AgentStatus::VerificationRequired
            })
            .count();
        let library_root = self.library()?.root().to_string_lossy().to_string();
        Ok(EngineInfo {
            contract: ENGINE_CONTRACT.to_string(),
            api_version: ENGINE_API_VERSION.to_string(),
            engine_version: APP_VERSION.to_string(),
            schema_version: self.db().schema_version()?,
            home: self.config().home.to_string_lossy().to_string(),
            data_dir: self.config().data_dir.to_string_lossy().to_string(),
            library_root,
            approval_ttl_minutes: APPROVAL_TTL_MINUTES,
            trusted_caller_roles: vec!["local", "cli", "gui"]
                .into_iter()
                .map(str::to_string)
                .collect(),
            denied_caller_roles: vec!["mcp", "remote"]
                .into_iter()
                .map(str::to_string)
                .collect(),
            transports: vec!["rust-crate", "cli-json", "mcp-stdio"]
                .into_iter()
                .map(str::to_string)
                .collect(),
            operations: engine_operations(),
            adapters: EngineAdapterSummary {
                total,
                l4_verified,
                verification_required,
            },
        })
    }

    /// Import a skill and create its install plan in one call. The returned
    /// plan still requires human approval and a one-time token before apply.
    /// If planning fails after a successful import the imported version stays
    /// in the library (imports are content-addressed and idempotent).
    pub fn engine_request_skill(&self, request: EngineSkillRequest) -> Result<EngineSkillPlan> {
        let agent_ids = self.resolve_agent_ids(&request.agents)?;
        let imported = self.import_skill(ImportRequest {
            source: request.source,
            skill_path: request.skill_path,
            version_label: request.version_label,
            notes: request.notes,
        })?;
        let plan = self.plan_install(InstallRequest {
            capability_id: imported.skill.id.clone(),
            version_id: Some(imported.version.id.clone()),
            agent_ids,
            strategy: request.strategy,
            force: request.force,
        })?;
        Ok(EngineSkillPlan { imported, plan })
    }

    /// Create a distribution plan for an existing MCP definition. The plan
    /// still requires human approval and a one-time token before apply.
    pub fn engine_request_mcp(&self, request: EngineMcpRequest) -> Result<OperationPlan> {
        let agent_ids = self.resolve_agent_ids(&request.agents)?;
        let servers = self.mcp_servers()?;
        let server = servers
            .iter()
            .find(|server| server.id == request.server || server.name == request.server)
            .ok_or_else(|| Error::not_found(format!("MCP server '{}' does not exist", request.server)))?;
        self.mcp_plan_distribute(McpDistributeRequest {
            server_id: server.id.clone(),
            agent_ids,
            force: request.force,
        })
    }

    /// Roll back an operation (or the most recent rollbackable one for
    /// `"last"`). Returns the pre-rollback view and the rollback result so
    /// callers can audit exactly what was undone.
    pub fn engine_rollback(&self, target: &str) -> Result<EngineRollback> {
        let operation_id = if target == "last" {
            self.list_operations(100)?
                .into_iter()
                .find(|operation| operation.can_rollback)
                .map(|operation| operation.id)
                .ok_or_else(|| Error::invalid_input("there is no rollbackable operation"))?
        } else {
            target.to_string()
        };
        let operation = self.get_operation(&operation_id)?;
        let result = self.rollback_operation(&operation_id)?;
        Ok(EngineRollback {
            rolled_back_operation_id: operation_id,
            operation,
            result,
        })
    }
}
