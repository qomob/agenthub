//! External engine API v1 tests: contract metadata and the request → preview →
//! approve → apply → rollback flow for other tools embedding AgentHub.
//!
//! Everything runs against an isolated fixture home; no real agent directory
//! is touched.

mod common;

use std::collections::BTreeMap;

use agenthub_core::adapters::all_adapters;
use agenthub_core::engine::*;
use agenthub_core::model::*;
use agenthub_core::Error as CoreError;
use common::*;

fn stdio_mcp(name: &str) -> McpUpsertRequest {
    McpUpsertRequest {
        id: None,
        name: name.to_string(),
        description: Some("engine API test server".to_string()),
        transport: McpTransport::Stdio,
        command: Some("npx".to_string()),
        args: vec!["-y".to_string(), "@example/engine-mcp".to_string()],
        url: None,
        headers: BTreeMap::new(),
        env_keys: Vec::new(),
        credential_refs: Vec::new(),
    }
}

#[test]
fn engine_info_exposes_a_stable_contract() {
    let fixture = Fixture::new();
    let hub = fixture.hub();
    let info = hub.engine_info().expect("engine info");

    assert_eq!(info.contract, ENGINE_CONTRACT);
    assert_eq!(info.api_version, "1");
    assert_eq!(info.engine_version, hub.app_version());
    assert!(info.schema_version >= 5, "schema version: {}", info.schema_version);
    assert_eq!(info.approval_ttl_minutes, 15);
    assert_eq!(
        info.home,
        fixture.home.to_string_lossy(),
        "engine info must report the active home"
    );
    assert!(info.data_dir.ends_with(".agenthub"));
    assert!(info.library_root.ends_with(".agenthub"));

    assert!(info.transports.iter().any(|t| t == "cli-json"));
    assert!(info.transports.iter().any(|t| t == "rust-crate"));
    assert_eq!(info.trusted_caller_roles, vec!["local", "cli", "gui"]);
    assert_eq!(info.denied_caller_roles, vec!["mcp", "remote"]);

    let names: Vec<&str> = info.operations.iter().map(|op| op.name.as_str()).collect();
    for required in [
        "engine.info",
        "engine.request_skill",
        "engine.request_mcp",
        "operations.preview",
        "operations.approve",
        "operations.apply",
        "operations.recover",
        "engine.rollback",
    ] {
        assert!(names.contains(&required), "missing operation {required}: {names:?}");
    }
    let apply = info
        .operations
        .iter()
        .find(|op| op.name == "operations.apply")
        .expect("operations.apply");
    assert!(apply.mutating && apply.requires_approval);
    let preview = info
        .operations
        .iter()
        .find(|op| op.name == "operations.preview")
        .expect("operations.preview");
    assert!(!preview.mutating && !preview.requires_approval);

    assert_eq!(info.adapters.total, all_adapters().len());
    assert!(info.adapters.l4_verified >= 1);
    assert!(info.adapters.verification_required <= info.adapters.total);
}

#[test]
fn engine_request_skill_imports_plans_but_never_writes_agent_directories() {
    let fixture = Fixture::new();
    let hub = fixture.hub();
    let folder = write_skill(
        &fixture.project.join("sources"),
        "engine-alpha",
        "Skill imported through the external engine API.",
        "engine alpha body",
    );
    let outcome = hub
        .engine_request_skill(EngineSkillRequest {
            source: ImportSource::Folder {
                path: folder.to_string_lossy().to_string(),
            },
            skill_path: None,
            version_label: None,
            notes: None,
            agents: vec!["codex".to_string(), "workbuddy".to_string()],
            strategy: Some(InstallStrategy::Copy),
            force: false,
        })
        .expect("engine request skill");

    assert!(outcome.imported.created);
    assert_eq!(outcome.imported.skill.slug, "engine-alpha");
    assert_eq!(outcome.plan.kind, OperationKind::Install);
    assert_eq!(outcome.plan.items.len(), 2);
    assert_eq!(outcome.plan.summary.create, 2);
    assert_eq!(outcome.plan.summary.blocked, 0);
    assert_eq!(outcome.plan.plan_hash.len(), 64);
    assert_eq!(
        outcome.plan.approval_state, "none",
        "a fresh request must not be approved"
    );

    let codex_target = fixture.codex_skills().join("engine-alpha");
    let workbuddy_target = fixture.workbuddy_skills().join("engine-alpha");
    assert!(!codex_target.exists(), "request must not write agent directories");
    assert!(!workbuddy_target.exists(), "request must not write agent directories");

    let view = hub
        .preview_operation(&outcome.plan.operation_id)
        .expect("preview");
    assert_eq!(view.plan_hash.as_deref(), Some(outcome.plan.plan_hash.as_str()));
    assert_eq!(view.approval_state, "none");

    // The shared approval chain still gates the actual write.
    let err = hub
        .apply_operation_approved_as(
            CallerRole::Cli,
            &outcome.plan.operation_id,
            "not-a-token",
            None,
        )
        .expect_err("apply without approval must fail");
    assert!(
        matches!(err, CoreError::Conflict(_) | CoreError::Blocked(_)),
        "unexpected error: {err}"
    );
    assert!(!codex_target.exists());

    let grant = hub
        .approve_operation_as(
            CallerRole::Cli,
            &outcome.plan.operation_id,
            &outcome.plan.plan_hash,
        )
        .expect("approve");
    let result = hub
        .apply_operation_approved_as(
            CallerRole::Cli,
            &outcome.plan.operation_id,
            &grant.approval_token,
            None,
        )
        .expect("apply with approval");
    assert_eq!(result.status, OperationStatus::Success);
    assert!(codex_target.join("SKILL.md").is_file());
    assert!(workbuddy_target.join("SKILL.md").is_file());

    // Rollback by "last" restores both targets and reports what was undone.
    let rollback = hub.engine_rollback("last").expect("engine rollback last");
    assert_eq!(rollback.rolled_back_operation_id, outcome.plan.operation_id);
    assert_eq!(rollback.result.status, OperationStatus::Success);
    assert!(!codex_target.exists(), "rollback must remove the deployed skill");
    assert!(!workbuddy_target.exists(), "rollback must remove the deployed skill");
    assert_eq!(rollback.operation.id, outcome.plan.operation_id);
}

#[test]
fn engine_resolves_unknown_agents_and_servers_as_invalid_input() {
    let fixture = Fixture::new();
    let hub = fixture.hub();
    let folder = write_skill(
        &fixture.project.join("sources"),
        "engine-beta",
        "Skill for invalid agent tests.",
        "engine beta body",
    );

    let err = hub
        .engine_request_skill(EngineSkillRequest {
            source: ImportSource::Folder {
                path: folder.to_string_lossy().to_string(),
            },
            skill_path: None,
            version_label: None,
            notes: None,
            agents: vec!["does-not-exist".to_string()],
            strategy: None,
            force: false,
        })
        .expect_err("unknown agent must be rejected");
    match err {
        CoreError::InvalidInput(message) => {
            assert!(message.contains("does-not-exist"), "message: {message}");
            assert!(message.contains("available agents"), "message: {message}");
        }
        other => panic!("expected InvalidInput, got {other}"),
    }

    let err = hub
        .engine_request_mcp(EngineMcpRequest {
            server: "missing-server".to_string(),
            agents: vec!["codex".to_string()],
            force: false,
        })
        .expect_err("unknown MCP server must be rejected");
    assert!(matches!(err, CoreError::NotFound(_)), "unexpected error: {err}");

    let err = hub
        .engine_rollback("missing-operation")
        .expect_err("unknown operation must be rejected");
    assert!(matches!(err, CoreError::NotFound(_)), "unexpected error: {err}");
}

#[test]
fn engine_request_mcp_plans_distribution_for_an_existing_definition() {
    let fixture = Fixture::new();
    let hub = fixture.hub();
    hub.mcp_upsert(stdio_mcp("engine-mcp"))
        .expect("upsert MCP server");

    let plan = hub
        .engine_request_mcp(EngineMcpRequest {
            server: "engine-mcp".to_string(),
            agents: vec!["codex".to_string()],
            force: false,
        })
        .expect("engine request mcp");
    assert_eq!(plan.kind, OperationKind::McpDistribute);
    assert_eq!(plan.items.len(), 1);
    assert_eq!(plan.summary.blocked, 0);
    assert_eq!(plan.plan_hash.len(), 64);
    assert_eq!(plan.approval_state, "none");
}
