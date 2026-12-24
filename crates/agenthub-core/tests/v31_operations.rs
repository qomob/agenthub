//! v3.1 Phase 1 safety-contract tests: plan hash, approval token, CAS,
//! durable journal, recovery and adapter evidence.

mod common;

use std::fs;
use std::path::Path;

use agenthub_core::model::*;
use agenthub_core::Error;

use common::*;

fn imported_alpha(fixture: &Fixture) -> (agenthub_core::AgentHub, String) {
    let folder = write_skill(
        &fixture.project.join("sources"),
        "alpha",
        "Alpha skill for v3.1 operation tests.",
        "alpha v1 body",
    );
    let hub = fixture.hub();
    let imported = hub.import_skill(folder_import(&folder)).expect("import alpha");
    (hub, imported.skill.id)
}

fn plan(hub: &agenthub_core::AgentHub, capability_id: &str, agents: &[&str]) -> OperationPlan {
    let fixture_targets = agent_ids(hub, agents);
    hub.plan_install(install_request(
        capability_id,
        fixture_targets,
        InstallStrategy::Copy,
    ))
    .expect("plan install")
}

fn target_for(fixture: &Fixture, agent: &str, slug: &str) -> std::path::PathBuf {
    match agent {
        "codex" => fixture.codex_skills().join(slug),
        "workbuddy" => fixture.workbuddy_skills().join(slug),
        other => panic!("unexpected agent {other}"),
    }
}

#[test]
fn plan_hash_is_stable_and_changes_with_targets() {
    let fixture = Fixture::new();
    let (hub, capability_id) = imported_alpha(&fixture);
    let first = plan(&hub, &capability_id, &["codex", "workbuddy"]);
    let second = plan(&hub, &capability_id, &["codex", "workbuddy"]);
    assert_eq!(first.plan_hash.len(), 64, "plan hash must be a sha256");
    assert_eq!(first.plan_hash, second.plan_hash, "same plan => same hash");
    assert!(!first.expires_at.is_empty());

    let single = plan(&hub, &capability_id, &["codex"]);
    assert_ne!(
        first.plan_hash, single.plan_hash,
        "different targets must produce a different plan hash"
    );

    // The persisted operation must expose the same hash and no approval yet.
    let view = hub.get_operation(&first.operation_id).expect("view");
    assert_eq!(view.plan_hash.as_deref(), Some(first.plan_hash.as_str()));
    assert_eq!(view.approval_state, "none");
    assert_eq!(view.steps.len(), 0);
}

#[test]
fn approval_binds_plan_hash_and_rejects_bad_tokens() {
    let fixture = Fixture::new();
    let (hub, capability_id) = imported_alpha(&fixture);
    let planned = plan(&hub, &capability_id, &["codex"]);

    // No approval yet: the raw apply entry point must refuse a bogus token.
    let err = hub
        .apply_operation_approved(&planned.operation_id, "not-a-token", None)
        .expect_err("apply without approval must fail");
    assert!(matches!(err, Error::Conflict(_) | Error::Blocked(_)), "unexpected: {err}");

    // A token bound to a different hash must be rejected.
    let wrong_hash = "0".repeat(64);
    let err = hub
        .approve_operation(&planned.operation_id, &wrong_hash)
        .expect_err("wrong plan hash must be rejected");
    assert!(matches!(err, Error::ExternalModification(_)), "unexpected: {err}");

    let grant = hub
        .approve_operation(&planned.operation_id, &planned.plan_hash)
        .expect("approve");
    assert_eq!(grant.plan_hash, planned.plan_hash);
    assert_eq!(grant.approval_token.len(), 64);

    let result = hub
        .apply_operation_approved(&planned.operation_id, &grant.approval_token, None)
        .expect("apply with approval");
    assert_eq!(result.status, OperationStatus::Success);

    let view = hub.get_operation(&planned.operation_id).expect("view");
    assert_eq!(view.approval_state, "approved");
    assert_eq!(view.steps.len(), 1);
    assert_eq!(view.steps[0].state, "applied");
    assert!(view.steps[0].after_hash.is_some());
    assert_eq!(
        fs::read_to_string(target_for(&fixture, "codex", "alpha").join("SKILL.md")).unwrap(),
        read(&target_for(&fixture, "codex", "alpha").join("SKILL.md"))
    );

    // The same token cannot be replayed after a successful apply.
    let err = hub
        .apply_operation_approved(&planned.operation_id, &grant.approval_token, None)
        .expect_err("completed operation cannot be applied twice");
    assert!(matches!(err, Error::Conflict(_)), "unexpected: {err}");
}

#[test]
fn expired_approval_is_rejected() {
    let fixture = Fixture::new();
    let (hub, capability_id) = imported_alpha(&fixture);
    let planned = plan(&hub, &capability_id, &["codex"]);
    let grant = hub
        .approve_operation(&planned.operation_id, &planned.plan_hash)
        .expect("approve");
    hub.db()
        .conn()
        .execute(
            "UPDATE operations SET approval_expires_at = '2000-01-01T00:00:00Z' WHERE id = ?1",
            [&planned.operation_id],
        )
        .expect("expire approval");
    let err = hub
        .apply_operation_approved(&planned.operation_id, &grant.approval_token, None)
        .expect_err("expired approval must fail");
    assert!(matches!(err, Error::Conflict(_)), "unexpected: {err}");
    assert!(
        !target_for(&fixture, "codex", "alpha").exists(),
        "no write may happen with an expired approval"
    );
}

#[test]
fn external_modification_between_plan_and_apply_is_not_overwritten() {
    let fixture = Fixture::new();
    let (hub, capability_id) = imported_alpha(&fixture);
    let planned = plan(&hub, &capability_id, &["codex"]);
    let grant = hub
        .approve_operation(&planned.operation_id, &planned.plan_hash)
        .expect("approve");

    // Another program creates the target path after the plan was approved.
    let target = target_for(&fixture, "codex", "alpha");
    fs::create_dir_all(&target).expect("create foreign target");
    fs::write(target.join("SKILL.md"), "foreign content").expect("write foreign skill");

    let err = hub
        .apply_operation_approved(&planned.operation_id, &grant.approval_token, None)
        .expect_err("CAS mismatch must abort");
    assert!(matches!(err, Error::ExternalModification(_)), "unexpected: {err}");
    assert_eq!(
        fs::read_to_string(target.join("SKILL.md")).expect("foreign file kept"),
        "foreign content",
        "external content must never be overwritten"
    );
}

#[test]
fn idempotency_key_returns_original_result_once() {
    let fixture = Fixture::new();
    let (hub, capability_id) = imported_alpha(&fixture);
    let planned = plan(&hub, &capability_id, &["codex"]);
    let grant = hub
        .approve_operation(&planned.operation_id, &planned.plan_hash)
        .expect("approve");
    let first = hub
        .apply_operation_approved(&planned.operation_id, &grant.approval_token, Some("idem-1"))
        .expect("apply");
    let replay = hub
        .apply_operation_approved(&planned.operation_id, &grant.approval_token, Some("idem-1"))
        .expect("idempotent replay");
    assert_eq!(first.status, replay.status);

    // A second operation may not reuse the key for different work.
    let other = plan(&hub, &capability_id, &["workbuddy"]);
    let other_grant = hub
        .approve_operation(&other.operation_id, &other.plan_hash)
        .expect("approve other");
    let err = hub
        .apply_operation_approved(&other.operation_id, &other_grant.approval_token, Some("idem-1"))
        .expect_err("key reuse must be rejected");
    assert!(matches!(err, Error::Conflict(_)), "unexpected: {err}");
}

#[test]
fn recovery_restores_own_writes_but_never_external_changes() {
    let fixture = Fixture::new();
    let (hub, capability_id) = imported_alpha(&fixture);
    let planned = plan(&hub, &capability_id, &["codex", "workbuddy"]);
    let grant = hub
        .approve_operation(&planned.operation_id, &planned.plan_hash)
        .expect("approve");
    hub.apply_operation_approved(&planned.operation_id, &grant.approval_token, None)
        .expect("apply");

    // Simulate a crash after a partial write: mark the operation as needing
    // recovery and let another program edit one of the two targets.
    let codex_target = target_for(&fixture, "codex", "alpha");
    let workbuddy_target = target_for(&fixture, "workbuddy", "alpha");
    fs::write(codex_target.join("SKILL.md"), "edited by another app").expect("external edit");
    hub.db()
        .conn()
        .execute(
            "UPDATE operations SET status = 'needs_manual_recovery' WHERE id = ?1",
            [&planned.operation_id],
        )
        .expect("mark partial");

    let report = hub
        .recover_operation(&planned.operation_id)
        .expect("recovery runs");
    assert_eq!(report.status, "needs_manual_recovery");
    assert_eq!(
        fs::read_to_string(codex_target.join("SKILL.md")).expect("codex kept"),
        "edited by another app",
        "recovery must not overwrite external edits"
    );
    assert!(
        !workbuddy_target.exists(),
        "the operation's own write should be rolled back"
    );
}

#[test]
fn recovery_rolls_back_own_writes_when_no_external_change() {
    let fixture = Fixture::new();
    let (hub, capability_id) = imported_alpha(&fixture);
    let planned = plan(&hub, &capability_id, &["codex", "workbuddy"]);
    let grant = hub
        .approve_operation(&planned.operation_id, &planned.plan_hash)
        .expect("approve");
    hub.apply_operation_approved(&planned.operation_id, &grant.approval_token, None)
        .expect("apply");
    hub.db()
        .conn()
        .execute(
            "UPDATE operations SET status = 'partial' WHERE id = ?1",
            [&planned.operation_id],
        )
        .expect("mark partial");
    let report = hub
        .recover_operation(&planned.operation_id)
        .expect("recovery runs");
    assert_eq!(report.status, "recovered");
    assert!(!target_for(&fixture, "codex", "alpha").exists());
    assert!(!target_for(&fixture, "workbuddy", "alpha").exists());
}

#[test]
fn recover_removes_orphan_copy_staging_directory() {
    let fixture = Fixture::new();
    let (hub, capability_id) = imported_alpha(&fixture);
    let planned = plan(&hub, &capability_id, &["codex"]);
    let staging = fixture
        .codex_skills()
        .join(format!(".agenthub-staging-{}-0", planned.operation_id));
    fs::create_dir_all(&staging).expect("staging dir");
    fs::write(staging.join("partial.txt"), "partial").expect("staging file");
    hub.db()
        .conn()
        .execute(
            "UPDATE operations SET status = 'running' WHERE id = ?1",
            [&planned.operation_id],
        )
        .expect("mark running");
    let report = hub
        .recover_operation(&planned.operation_id)
        .expect("recovery runs");
    assert_eq!(report.status, "recovered");
    assert!(!staging.exists(), "orphan staging directory must be removed");
    assert!(
        report
            .diagnostics
            .iter()
            .any(|line| line.contains("removed orphan staging")),
        "diagnostics: {:?}",
        report.diagnostics
    );
    assert!(!target_for(&fixture, "codex", "alpha").exists());
}

#[test]
fn apply_rejects_tampered_plan_target_outside_allowed_roots() {
    let fixture = Fixture::new();
    let (hub, capability_id) = imported_alpha(&fixture);
    let planned = plan(&hub, &capability_id, &["codex"]);

    let row = hub
        .db()
        .get_operation(&planned.operation_id)
        .expect("read operation")
        .expect("operation row");
    let mut tampered: OperationPlan = serde_json::from_str(&row.plan).expect("plan json");
    let outside = fixture.home.join("outside-evil");
    tampered.items[0].target_path = outside.to_string_lossy().to_string();
    // Recompute the stored plan hash so the whitelist assertion — not the
    // hash check — is what rejects this plan.
    let new_hash = agenthub_core::ops::plan_digest(&tampered.kind, &tampered.items);
    let plan_json = serde_json::to_string(&tampered).expect("serialize plan");
    hub.db()
        .conn()
        .execute(
            "UPDATE operations SET plan = ?1, plan_hash = ?2 WHERE id = ?3",
            (&plan_json, &new_hash, &planned.operation_id),
        )
        .expect("tamper plan");

    let err = hub
        .apply_operation(&planned.operation_id, false)
        .expect_err("target outside allowed roots must be refused");
    assert!(matches!(err, Error::Blocked(_)), "unexpected error: {err}");
    assert!(err.to_string().contains("allowed roots"), "{err}");
    assert!(!outside.exists(), "tampered target must never be written");
    assert!(!target_for(&fixture, "codex", "alpha").exists());
}

#[test]
fn adapter_evidence_is_conservative() {
    let fixture = Fixture::new();
    let hub = fixture.hub();
    let agents = hub.list_agents().expect("agents");
    let codex = agents.iter().find(|agent| agent.key == "codex").expect("codex");
    let inspection = hub.agent_inspect(&codex.id).expect("inspect");
    assert!(inspection.capabilities.len() >= 11);
    for capability in &inspection.capabilities {
        assert_ne!(
            capability.support_state, "verified_runtime",
            "Phase 1 must not claim runtime verification for {}",
            capability.feature_key
        );
        let allowed = [
            "verified_runtime",
            "verified_config",
            "documented",
            "community",
            "assumed",
            "unsupported",
            "manual",
            "unverified",
        ];
        assert!(allowed.contains(&capability.support_state.as_str()));
        assert_eq!(capability.agent_key, "codex");
    }
    let write_skills = inspection
        .capabilities
        .iter()
        .find(|capability| capability.feature_key == "write_skills")
        .expect("write_skills evidence");
    assert_eq!(write_skills.support_state, "unverified");
    let read_skills = inspection
        .capabilities
        .iter()
        .find(|capability| capability.feature_key == "read_skills")
        .expect("read_skills evidence");
    assert!(matches!(
        read_skills.support_state.as_str(),
        "verified_config" | "unverified"
    ));
}

#[test]
fn v3_migration_creates_a_pre_migration_backup() {
    let temp = tempfile::tempdir().expect("temp dir");
    let home = temp.path().join("migrate-home");
    let config = agenthub_core::CoreConfig::for_home(&home);
    {
        let hub = agenthub_core::AgentHub::open(config.clone()).expect("first open");
        hub.db()
            .conn()
            .execute_batch(
                "DROP TABLE IF EXISTS operation_steps;
                 DROP TABLE IF EXISTS adapter_evidence;
                 DROP TABLE IF EXISTS audit_events;
                 DROP TABLE IF EXISTS schema_migrations;
                 PRAGMA user_version = 2;",
            )
            .expect("simulate v2 database");
    }
    let _hub = agenthub_core::AgentHub::open(config.clone()).expect("reopen migrates");
    let backups = config.data_dir.join("backups");
    let mut found = false;
    for entry in fs::read_dir(&backups).expect("backups dir") {
        let entry = entry.expect("entry");
        if entry
            .file_name()
            .to_string_lossy()
            .starts_with("pre-migration-v2-")
        {
            found = true;
            assert!(entry.path().join("agenthub.db").is_file());
            assert!(entry.path().join("manifest.json").is_file());
        }
    }
    assert!(found, "pre-migration backup was not created");
    let integrity = _hub.integrity_report().expect("integrity");
    assert!(integrity.ok, "integrity: {:?}", integrity.details);
    // SCHEMA_V4 ("my-ai-stack-v1") moved the version pin.
    assert_eq!(integrity.schema_version, 5);
    let _: &Path = backups.as_path();
}

#[test]
fn approved_uninstall_removes_deployment_and_keeps_library_version() {
    let fixture = Fixture::new();
    let (hub, capability_id) = imported_alpha(&fixture);
    let planned = plan(&hub, &capability_id, &["codex"]);
    let grant = hub
        .approve_operation(&planned.operation_id, &planned.plan_hash)
        .expect("approve install");
    hub.apply_operation_approved(&planned.operation_id, &grant.approval_token, None)
        .expect("apply install");
    assert!(target_for(&fixture, "codex", "alpha").join("SKILL.md").is_file());

    let skill = hub.list_skills().expect("skills").into_iter().find(|skill| skill.id == capability_id).expect("skill");
    let installation_ids: Vec<String> = skill
        .installations
        .iter()
        .map(|installation| installation.id.clone())
        .collect();
    assert_eq!(installation_ids.len(), 1, "installation was recorded");
    let version_id = skill.current_version_id.clone();

    let uninstall = hub
        .plan_uninstall(UninstallRequest {
            installation_ids,
            force: false,
        })
        .expect("plan uninstall");
    let uninstall_grant = hub
        .approve_operation(&uninstall.operation_id, &uninstall.plan_hash)
        .expect("approve uninstall");
    let result = hub
        .apply_operation_approved(&uninstall.operation_id, &uninstall_grant.approval_token, None)
        .expect("apply uninstall");
    assert_eq!(result.status, OperationStatus::Success);
    assert!(!target_for(&fixture, "codex", "alpha").exists());
    assert!(
        hub.get_skill(&capability_id)
            .expect("skill detail")
            .versions
            .iter()
            .any(|version| version.id == version_id),
        "central library version must survive uninstall"
    );
    let view = hub.get_operation(&uninstall.operation_id).expect("view");
    assert_eq!(view.steps.len(), 1);
    assert_eq!(view.steps[0].state, "applied");
}

#[test]
fn backup_restore_round_trip_creates_safety_copy() {
    let fixture = Fixture::new();
    let mut hub = fixture.hub();
    let folder = write_skill(
        &fixture.project.join("sources"),
        "before-backup",
        "Present before the backup.",
        "v1",
    );
    let imported = hub.import_skill(folder_import(&folder)).expect("import");
    let id = imported.skill.id.clone();
    let backup = hub.create_backup().expect("create backup");
    assert_eq!(hub.list_skills().expect("skills").len(), 1);

    // Add another skill after the snapshot.
    let later = write_skill(
        &fixture.project.join("sources"),
        "after-backup",
        "Added after the backup.",
        "v2",
    );
    hub.import_skill(folder_import(&later)).expect("import later");
    assert_eq!(hub.list_skills().expect("skills").len(), 2);

    let restored = hub.restore_backup(&backup.id).expect("restore");
    assert!(restored.integrity_ok);
    // The snapshot was taken from the current (v5) database.
    assert_eq!(restored.schema_version, 5);
    assert_eq!(restored.capability_count, 1);
    let skills = hub.list_skills().expect("skills after restore");
    assert_eq!(skills.len(), 1);
    assert_eq!(skills[0].id, id);
    assert_ne!(restored.safety_backup_id, backup.id);
    assert!(hub
        .list_backups()
        .expect("backups")
        .iter()
        .any(|view| view.id == restored.safety_backup_id));
    assert!(hub.integrity_report().expect("integrity").ok);
}

#[test]
fn restore_rejects_tampered_or_invalid_backups_without_touching_live_db() {
    let fixture = Fixture::new();
    let mut hub = fixture.hub();
    let folder = write_skill(
        &fixture.project.join("sources"),
        "keep-me",
        "Must survive failed restores.",
        "v1",
    );
    hub.import_skill(folder_import(&folder)).expect("import");
    let backup = hub.create_backup().expect("create backup");
    assert_eq!(hub.list_skills().expect("skills").len(), 1);

    // A path traversal id must be rejected before any filesystem access.
    let err = hub.restore_backup("../backup-evil").expect_err("invalid id");
    assert!(matches!(err, Error::InvalidSkill(_)), "unexpected: {err}");

    // Tamper with the snapshot; checksum validation must refuse it.
    let backup_db = Path::new(&backup.path).join("agenthub.db");
    let mut bytes = fs::read(&backup_db).expect("read backup");
    if let Some(last) = bytes.last_mut() {
        *last ^= 0xff;
    }
    fs::write(backup_db, bytes).expect("write tampered backup");
    let err = hub.restore_backup(&backup.id).expect_err("tamper rejected");
    assert!(matches!(err, Error::Verification(_)), "unexpected: {err}");
    assert_eq!(hub.list_skills().expect("skills").len(), 1);
    assert!(hub.db().integrity_check().expect("integrity").ok);
}

#[test]
fn caller_roles_gate_approval_and_apply_and_are_audited() {
    let fixture = Fixture::new();
    let (hub, capability_id) = imported_alpha(&fixture);
    let planned = plan(&hub, &capability_id, &["codex"]);

    // Non-local surfaces cannot approve: no state change, no disk write.
    for role in [CallerRole::Mcp, CallerRole::Remote] {
        let err = hub
            .approve_operation_as(role, &planned.operation_id, &planned.plan_hash)
            .expect_err("non-local approve must be blocked");
        assert!(matches!(err, Error::Blocked(_)), "unexpected: {err}");
    }
    let view = hub.get_operation(&planned.operation_id).expect("view");
    assert_eq!(view.approval_state, "none");
    assert!(view.approved_by.is_none());
    assert!(!target_for(&fixture, "codex", "alpha").exists());

    // CLI approval is recorded with the surface label and structured role.
    let grant = hub
        .approve_operation_as(CallerRole::Cli, &planned.operation_id, &planned.plan_hash)
        .expect("cli approve");
    assert_eq!(grant.caller_role, CallerRole::Cli);
    assert_eq!(grant.caller_role.as_str(), "cli");
    let view = hub.get_operation(&planned.operation_id).expect("view");
    assert_eq!(view.approval_state, "approved");
    assert_eq!(view.approved_by.as_deref(), Some("local-user(cli)"));

    // A non-local caller cannot redeem a valid local approval token.
    for role in [CallerRole::Mcp, CallerRole::Remote] {
        let err = hub
            .apply_operation_approved_as(role, &planned.operation_id, &grant.approval_token, None)
            .expect_err("non-local apply must be blocked");
        assert!(matches!(err, Error::Blocked(_)), "unexpected: {err}");
    }
    assert!(
        !target_for(&fixture, "codex", "alpha").exists(),
        "blocked apply must not write anything"
    );

    // A trusted local surface (GUI) can redeem the local approval.
    let result = hub
        .apply_operation_approved_as(
            CallerRole::Gui,
            &planned.operation_id,
            &grant.approval_token,
            None,
        )
        .expect("gui apply with local approval");
    assert_eq!(result.status, OperationStatus::Success);
    assert!(target_for(&fixture, "codex", "alpha").join("SKILL.md").is_file());

    // Approval and apply both appear in the audit trail with their roles.
    let events = hub.db().list_audit_events(100).expect("audit events");
    let approved = events
        .iter()
        .find(|event| event.event_key == "operation.approved")
        .expect("operation.approved audit event");
    assert_eq!(approved.actor, "local-user(cli)");
    assert!(
        approved.event_json_redacted.contains("\"callerRole\":\"cli\""),
        "approval audit must record the role: {}",
        approved.event_json_redacted
    );
    let applied = events
        .iter()
        .find(|event| event.event_key == "operation.apply")
        .expect("operation.apply audit event");
    assert_eq!(applied.actor, "local-user(gui)");
    assert!(
        applied.event_json_redacted.contains("\"callerRole\":\"gui\""),
        "apply audit must record the role: {}",
        applied.event_json_redacted
    );
}

#[test]
fn gui_and_local_approval_labels_are_distinct() {
    let fixture = Fixture::new();
    let (hub, capability_id) = imported_alpha(&fixture);
    let planned = plan(&hub, &capability_id, &["codex"]);
    let grant = hub
        .approve_operation_as(CallerRole::Gui, &planned.operation_id, &planned.plan_hash)
        .expect("gui approve");
    assert_eq!(grant.caller_role, CallerRole::Gui);
    let view = hub.get_operation(&planned.operation_id).expect("view");
    assert_eq!(view.approved_by.as_deref(), Some("local-user(gui)"));

    // The legacy bare entry point remains a local-user approval.
    let other = plan(&hub, &capability_id, &["codex", "workbuddy"]);
    let local = hub
        .approve_operation(&other.operation_id, &other.plan_hash)
        .expect("local approve");
    assert_eq!(local.caller_role, CallerRole::Local);
    let local_view = hub.get_operation(&other.operation_id).expect("view");
    assert_eq!(local_view.approved_by.as_deref(), Some("local-user"));
}

#[test]
fn audit_events_are_pruned_to_retention_limit() {
    let fixture = Fixture::new();
    let hub = fixture.hub();
    for index in 0..6 {
        hub.db()
            .insert_audit_event(
                "tester",
                &format!("test.event.{index}"),
                None,
                &serde_json::json!({ "n": index }),
            )
            .expect("insert audit event");
    }
    assert_eq!(hub.db().list_audit_events(100).expect("list").len(), 6);
    assert_eq!(hub.db().prune_audit_events(3).expect("prune"), 3);
    let kept = hub.db().list_audit_events(100).expect("list");
    assert_eq!(kept.len(), 3);
    assert!(
        kept.iter().all(|row| row.event_key != "test.event.0" && row.event_key != "test.event.1" && row.event_key != "test.event.2"),
        "oldest events must be the ones pruned: {:?}",
        kept.iter().map(|row| &row.event_key).collect::<Vec<_>>()
    );
    // Inserting new events continues to keep the table at the retention cap.
    hub.db()
        .insert_audit_event("tester", "test.event.after", None, &serde_json::json!({}))
        .expect("insert after prune");
    assert!(hub
        .db()
        .list_audit_events(100)
        .expect("list")
        .iter()
        .any(|row| row.event_key == "test.event.after"));
}
