//! External engine API v1 CLI tests.
//!
//! An external tool only speaks `--json` to the CLI sidecar: every engine
//! flow step must return the shared `ApiResult` envelope, write success to
//! stdout / failures to stderr with a classified error code, and never touch
//! Agent directories until the approval chain is completed.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use agenthub_core::model::*;
use agenthub_core::{AgentHub, CoreConfig};
use serde_json::Value;
use tempfile::TempDir;

const SKILL_MD: &str = "---\nname: engine-cli\ndescription: external engine API CLI test skill.\nversion: 1.0.0\n---\n\n# engine-cli\n\nbody\n";

fn cli(home: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_agenthub"))
        .env("AGENTHUB_HOME", home)
        .env_remove("AGENTHUB_DATA_DIR")
        .args(args)
        .output()
        .expect("run agenthub CLI")
}

fn exit_code(output: &Output) -> i32 {
    output
        .status
        .code()
        .unwrap_or_else(|| panic!("CLI terminated by signal: {output:?}"))
}

fn stdout_json(output: &Output) -> Value {
    serde_json::from_slice(&output.stdout).unwrap_or_else(|err| {
        panic!(
            "stdout is not valid JSON ({err})\nstdout: {}\nstderr: {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        )
    })
}

fn stderr_json(output: &Output) -> Value {
    serde_json::from_slice(&output.stderr).unwrap_or_else(|err| {
        panic!(
            "stderr is not a JSON error envelope ({err})\nstdout: {}\nstderr: {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        )
    })
}

fn assert_exit(output: &Output, expected: i32) {
    assert_eq!(
        exit_code(output),
        expected,
        "unexpected exit code\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

fn assert_ok_envelope(output: &Output, expected_exit: i32) -> Value {
    assert_exit(output, expected_exit);
    let envelope = stdout_json(output);
    assert_eq!(envelope["ok"], true, "envelope: {envelope}");
    assert!(
        envelope["data"].is_object(),
        "success envelope must carry data: {envelope}"
    );
    assert!(
        envelope.get("error").is_none(),
        "success envelope must not carry error: {envelope}"
    );
    assert!(
        !envelope["requestId"].as_str().unwrap_or_default().is_empty(),
        "every envelope must carry a requestId: {envelope}"
    );
    envelope
}

fn assert_error_envelope(output: &Output, expected_exit: i32, expected_code: &str) -> Value {
    assert_exit(output, expected_exit);
    assert!(
        output.stdout.is_empty(),
        "failure output must go to stderr only, stdout was: {}",
        String::from_utf8_lossy(&output.stdout)
    );
    let envelope = stderr_json(output);
    assert_eq!(envelope["ok"], false, "envelope: {envelope}");
    let error = envelope["error"].clone();
    assert_eq!(error["code"], expected_code, "envelope: {envelope}");
    assert!(
        error["message"].as_str().unwrap_or_default().len() > 3,
        "error message must explain the failure: {envelope}"
    );
    assert!(error["retryable"].is_boolean(), "error.retryable missing: {envelope}");
    assert!(
        !envelope["requestId"].as_str().unwrap_or_default().is_empty(),
        "every envelope must carry a requestId: {envelope}"
    );
    error
}

struct Fixture {
    _temp: TempDir,
    home: PathBuf,
    source: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().expect("temp dir");
        let home = temp.path().join("home");
        fs::create_dir_all(home.join(".codex")).expect("fake .codex");
        fs::create_dir_all(home.join(".workbuddy")).expect("fake .workbuddy");
        let source = temp.path().join("sources/engine-cli");
        fs::create_dir_all(&source).expect("skill source dir");
        fs::write(source.join("SKILL.md"), SKILL_MD).expect("write SKILL.md");
        Fixture {
            _temp: temp,
            home,
            source,
        }
    }

    fn cli(&self, args: &[&str]) -> Output {
        cli(&self.home, args)
    }

    fn codex_target(&self) -> PathBuf {
        self.home.join(".codex/skills/engine-cli")
    }

    fn workbuddy_target(&self) -> PathBuf {
        self.home.join(".workbuddy/skills/engine-cli")
    }
}

#[test]
fn engine_info_is_a_machine_readable_contract() {
    let fixture = Fixture::new();
    let output = fixture.cli(&["--json", "engine", "info"]);
    let envelope = assert_ok_envelope(&output, 0);
    let data = &envelope["data"];
    assert_eq!(data["contract"], "agenthub.engine");
    assert_eq!(data["apiVersion"], "1");
    assert_eq!(
        data["engineVersion"],
        env!("CARGO_PKG_VERSION"),
        "engine version must match the binary crate version"
    );
    assert!(data["schemaVersion"].as_i64().unwrap_or(0) >= 5);
    assert_eq!(data["approvalTtlMinutes"], 15);
    assert_eq!(
        data["home"],
        fixture.home.to_string_lossy().as_ref(),
        "engine info must report the isolated home"
    );
    assert!(data["transports"]
        .as_array()
        .expect("transports")
        .iter()
        .any(|value| value == "cli-json"));
    let operations: Vec<&str> = data["operations"]
        .as_array()
        .expect("operations")
        .iter()
        .filter_map(|op| op["name"].as_str())
        .collect();
    assert!(operations.contains(&"engine.request_skill"), "{operations:?}");
    assert!(operations.contains(&"operations.apply"), "{operations:?}");
    assert!(operations.contains(&"engine.rollback"), "{operations:?}");
    assert!(
        data["adapters"]["total"].as_u64().unwrap_or(0) >= 40,
        "adapter summary: {}",
        data["adapters"]
    );
}

#[test]
fn external_tool_can_run_the_full_safe_change_flow_using_only_json_envelopes() {
    let fixture = Fixture::new();
    let source = fixture.source.to_string_lossy().to_string();

    // 1. Request: import + plan; no Agent directory is written.
    let request = fixture.cli(&[
        "--json",
        "engine",
        "request-skill",
        "--path",
        &source,
        "--agents",
        "codex,workbuddy",
    ]);
    let request = assert_ok_envelope(&request, 0);
    let operation_id = request["data"]["plan"]["operationId"]
        .as_str()
        .expect("operationId")
        .to_string();
    let plan_hash = request["data"]["plan"]["planHash"]
        .as_str()
        .expect("planHash")
        .to_string();
    assert_eq!(plan_hash.len(), 64);
    assert_eq!(request["data"]["imported"]["skill"]["slug"], "engine-cli");
    assert_eq!(
        request["data"]["plan"]["approvalState"], "none",
        "request must not approve the plan"
    );
    assert!(
        !fixture.codex_target().exists() && !fixture.workbuddy_target().exists(),
        "request-skill must not write Agent directories"
    );

    // 2. Preview the persisted plan with the shared v3.1 envelope.
    let preview = fixture.cli(&["--json", "operations", "preview", &operation_id]);
    let preview = assert_ok_envelope(&preview, 0);
    assert_eq!(preview["data"]["planHash"], plan_hash);
    assert_eq!(preview["data"]["approvalState"], "none");

    // 3. Apply with a fake token is refused with PLAN_STALE / exit 4.
    let refused = fixture.cli(&[
        "--json",
        "operations",
        "apply",
        &operation_id,
        "--token",
        "not-a-real-token",
    ]);
    assert_error_envelope(&refused, 4, "PLAN_STALE");
    assert!(!fixture.codex_target().exists());

    // 4. Approve binds the plan hash and returns a one-time token.
    let approve = fixture.cli(&[
        "--json",
        "operations",
        "approve",
        &operation_id,
        "--plan-hash",
        &plan_hash,
    ]);
    let approve = assert_ok_envelope(&approve, 0);
    assert_eq!(approve["data"]["callerRole"], "cli");
    assert_eq!(approve["data"]["planHash"], plan_hash);
    let token = approve["data"]["approvalToken"]
        .as_str()
        .expect("approvalToken")
        .to_string();

    // 5. Apply with the token and an idempotency key.
    let apply = fixture.cli(&[
        "--json",
        "operations",
        "apply",
        &operation_id,
        "--token",
        &token,
        "--idempotency-key",
        "external-tool-1",
    ]);
    let apply = assert_ok_envelope(&apply, 0);
    assert_eq!(apply["data"]["status"], "success");
    assert_eq!(apply["data"]["planHash"], plan_hash);
    assert_eq!(apply["data"]["idempotencyKey"], "external-tool-1");
    assert!(fixture.codex_target().join("SKILL.md").is_file());
    assert!(fixture.workbuddy_target().join("SKILL.md").is_file());

    // 6. Rollback removes both deployments and returns the envelope.
    let rollback = fixture.cli(&["--json", "engine", "rollback", &operation_id]);
    let rollback = assert_ok_envelope(&rollback, 0);
    assert_eq!(rollback["data"]["rolledBackOperationId"], operation_id);
    assert_eq!(rollback["data"]["result"]["status"], "success");
    assert!(
        !fixture.codex_target().exists() && !fixture.workbuddy_target().exists(),
        "rollback must remove deployed targets"
    );
}

#[test]
fn engine_errors_are_classified_on_stderr_and_write_nothing() {
    let fixture = Fixture::new();
    let source = fixture.source.to_string_lossy().to_string();

    let unknown_agent = fixture.cli(&[
        "--json",
        "engine",
        "request-skill",
        "--path",
        &source,
        "--agents",
        "no-such-agent",
    ]);
    let error = assert_error_envelope(&unknown_agent, 3, "INVALID_INPUT");
    let message = error["message"].as_str().unwrap_or_default();
    assert!(message.contains("no-such-agent"), "message: {message}");
    assert!(message.contains("available agents"), "message: {message}");
    assert!(
        !fixture.codex_target().exists() && !fixture.workbuddy_target().exists(),
        "a failed request must not write Agent directories"
    );

    let unknown_server = fixture.cli(&[
        "--json",
        "engine",
        "request-mcp",
        "--server",
        "missing-mcp",
        "--agents",
        "codex",
    ]);
    assert_error_envelope(&unknown_server, 3, "INVALID_INPUT");

    let missing_path = fixture.cli(&[
        "--json",
        "engine",
        "request-skill",
        "--path",
        "/definitely/not/a/real/skill/path",
        "--agents",
        "codex",
    ]);
    assert_error_envelope(&missing_path, 3, "INVALID_INPUT");

    let no_rollback = fixture.cli(&["--json", "engine", "rollback", "last"]);
    assert_error_envelope(&no_rollback, 3, "INVALID_INPUT");
}

#[test]
fn engine_request_mcp_plans_an_existing_definition() {
    let fixture = Fixture::new();
    {
        let hub = AgentHub::open(CoreConfig::for_home(&fixture.home)).expect("open hub");
        hub.mcp_upsert(McpUpsertRequest {
            id: None,
            name: "engine-mcp".to_string(),
            description: Some("engine API CLI test server".to_string()),
            transport: McpTransport::Stdio,
            command: Some("npx".to_string()),
            args: vec!["-y".to_string(), "@example/engine-mcp".to_string()],
            url: None,
            headers: BTreeMap::new(),
            env_keys: Vec::new(),
            credential_refs: Vec::new(),
        })
        .expect("upsert MCP definition");
    }

    let output = fixture.cli(&[
        "--json",
        "engine",
        "request-mcp",
        "--server",
        "engine-mcp",
        "--agents",
        "codex",
    ]);
    let envelope = assert_ok_envelope(&output, 0);
    assert_eq!(envelope["data"]["kind"], "mcp_distribute");
    assert_eq!(envelope["data"]["approvalState"], "none");
    assert_eq!(
        envelope["data"]["planHash"].as_str().map(str::len),
        Some(64)
    );
    assert_eq!(
        envelope["data"]["items"].as_array().map(Vec::len),
        Some(1)
    );
}
