//! Collaboration layer CLI contract tests (L1 `mcp serve`, L2 handoffs,
//! bootstrap skill and L3 verifier flags). Each command runs as a real process
//! against an isolated temporary `AGENTHUB_HOME`.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use agenthub_core::model::*;
use agenthub_core::{AgentHub, CoreConfig};
use serde_json::Value;
use tempfile::TempDir;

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

fn home_with_agents(temp: &TempDir, agent_dirs: &[&str]) -> PathBuf {
    let home = temp.path().join("home");
    fs::create_dir_all(&home).expect("create home");
    for dir in agent_dirs {
        fs::create_dir_all(home.join(dir)).expect("create agent dir");
    }
    home
}

fn write_skill(parent: &Path, name: &str) -> PathBuf {
    let folder = parent.join(name);
    fs::create_dir_all(&folder).expect("create skill folder");
    fs::write(
        folder.join("SKILL.md"),
        format!("---\nname: {name}\ndescription: CLI collab test skill\nversion: 1.0.0\n---\n\n# {name}\n\nbody\n"),
    )
    .expect("write SKILL.md");
    folder
}

#[test]
fn projects_add_and_handoff_new_list_show_json() {
    let temp = TempDir::new().expect("tempdir");
    let home = home_with_agents(&temp, &[".codex"]);
    let project = temp.path().join("project");
    fs::create_dir_all(&project).expect("project");
    let project_str = project.to_string_lossy().to_string();

    let added = cli(&home, &["projects", "add", &project_str, "--json"]);
    assert_eq!(exit_code(&added), 0, "stderr: {}", String::from_utf8_lossy(&added.stderr));
    let roots: Vec<String> = serde_json::from_value(stdout_json(&added)).expect("roots");
    assert!(roots.iter().any(|root| root.ends_with("project")), "{roots:?}");

    let created = cli(
        &home,
        &[
            "handoff",
            "new",
            "--project",
            &project_str,
            "--goal",
            "Ship the CLI handoff",
            "--from",
            "codex",
            "--to",
            "zcode",
            "--done",
            "wrote parser",
            "--next-step",
            "run the CLI tests",
            "--changed-file",
            "crates/cli.rs",
            "--json",
        ],
    );
    assert_eq!(exit_code(&created), 0, "stderr: {}", String::from_utf8_lossy(&created.stderr));
    let handoff = stdout_json(&created);
    let id = handoff["id"].as_str().expect("handoff id").to_string();
    assert_eq!(handoff["goal"], "Ship the CLI handoff");
    assert_eq!(handoff["status"], "in_progress");
    assert_eq!(handoff["fromAgent"], "codex");
    assert_eq!(handoff["toAgent"], "zcode");
    assert_eq!(handoff["done"][0], "wrote parser");
    assert_eq!(handoff["nextSteps"][0], "run the CLI tests");
    assert_eq!(handoff["changedFiles"][0], "crates/cli.rs");
    assert!(project.join(".agenthub/handoffs").join(format!("{id}.json")).is_file());
    assert!(project.join(".agenthub/handoffs").join(format!("{id}.md")).is_file());

    let listed = cli(&home, &["handoff", "list", "--project", &project_str, "--json"]);
    assert_eq!(exit_code(&listed), 0);
    let handoffs = stdout_json(&listed);
    assert_eq!(handoffs.as_array().expect("array").len(), 1);
    assert_eq!(handoffs[0]["id"], id);

    let shown = cli(&home, &["handoff", "show", &id, "--project", &project_str]);
    assert_eq!(exit_code(&shown), 0);
    let text = String::from_utf8_lossy(&shown.stdout);
    assert!(text.contains("# Agent Handoff"), "{text}");
    assert!(text.contains("Ship the CLI handoff"), "{text}");

    // Unregistered project is refused.
    let other = temp.path().join("unregistered");
    fs::create_dir_all(&other).expect("other dir");
    let refused = cli(
        &home,
        &["handoff", "list", "--project", &other.to_string_lossy()],
    );
    assert_ne!(exit_code(&refused), 0);
    assert!(
        String::from_utf8_lossy(&refused.stderr).contains("not registered"),
        "stderr: {}",
        String::from_utf8_lossy(&refused.stderr)
    );
}

#[test]
fn handoff_task_line_filters_and_similar_hint_cli() {
    let temp = TempDir::new().expect("tempdir");
    let home = home_with_agents(&temp, &[".codex", ".zcode", ".dsh"]);
    let project = temp.path().join("project");
    fs::create_dir_all(&project).expect("project");
    let project_str = project.to_string_lossy().to_string();
    let added = cli(&home, &["projects", "add", &project_str, "--json"]);
    assert_eq!(
        exit_code(&added),
        0,
        "stderr: {}",
        String::from_utf8_lossy(&added.stderr)
    );

    let root_out = cli(
        &home,
        &[
            "handoff",
            "new",
            "--project",
            &project_str,
            "--goal",
            "Avatar request",
            "--from",
            "codex",
            "--to",
            "zcode",
            "--topic",
            "avatar-gen",
            "--json",
        ],
    );
    assert_eq!(
        exit_code(&root_out),
        0,
        "stderr: {}",
        String::from_utf8_lossy(&root_out.stderr)
    );
    let root = stdout_json(&root_out);
    let root_id = root["id"].as_str().expect("root id").to_string();
    assert_eq!(root["topic"], "avatar-gen");
    assert_eq!(root["parentId"], Value::Null);
    assert_eq!(root["similarHandoffs"], serde_json::json!([]));

    let child_out = cli(
        &home,
        &[
            "handoff",
            "new",
            "--project",
            &project_str,
            "--goal",
            "Implement avatar pipeline",
            "--from",
            "zcode",
            "--to",
            "dsh",
            "--parent-id",
            &root_id,
            "--status",
            "ready_for_review",
            "--json",
        ],
    );
    assert_eq!(
        exit_code(&child_out),
        0,
        "stderr: {}",
        String::from_utf8_lossy(&child_out.stderr)
    );
    let child = stdout_json(&child_out);
    let child_id = child["id"].as_str().expect("child id").to_string();
    assert_eq!(child["topic"], "avatar-gen", "topic inherited: {child}");
    assert_eq!(child["parentId"], root_id);
    assert_eq!(child["status"], "ready_for_review");
    let similar = child["similarHandoffs"]
        .as_array()
        .expect("similarHandoffs");
    assert!(
        similar.iter().any(|item| item["id"] == root_id),
        "active same-topic handoff must be suggested: {child}"
    );

    let filtered = cli(
        &home,
        &[
            "handoff",
            "list",
            "--project",
            &project_str,
            "--topic",
            "avatar-gen",
            "--json",
        ],
    );
    assert_eq!(exit_code(&filtered), 0);
    assert_eq!(
        stdout_json(&filtered).as_array().expect("array").len(),
        2,
        "topic filter must return both handoffs"
    );

    let limited = cli(
        &home,
        &[
            "handoff",
            "list",
            "--project",
            &project_str,
            "--query",
            "pipeline",
            "--limit",
            "1",
            "--json",
        ],
    );
    assert_eq!(exit_code(&limited), 0);
    let limited_list = stdout_json(&limited);
    assert_eq!(limited_list.as_array().expect("array").len(), 1);
    assert_eq!(limited_list[0]["id"], child_id);

    let bad_status = cli(
        &home,
        &["handoff", "list", "--project", &project_str, "--status", "shipped"],
    );
    assert_ne!(exit_code(&bad_status), 0, "invalid status filter must fail");

    let missing_parent = cli(
        &home,
        &[
            "handoff",
            "new",
            "--project",
            &project_str,
            "--goal",
            "Orphan task",
            "--from",
            "codex",
            "--parent-id",
            "ho-missing",
            "--json",
        ],
    );
    assert_ne!(exit_code(&missing_parent), 0);
    assert!(
        String::from_utf8_lossy(&missing_parent.stderr).contains("does not exist"),
        "stderr: {}",
        String::from_utf8_lossy(&missing_parent.stderr)
    );

    let shown = cli(&home, &["handoff", "show", &child_id, "--project", &project_str]);
    assert_eq!(exit_code(&shown), 0);
    let text = String::from_utf8_lossy(&shown.stdout);
    assert!(text.contains("**Topic**: avatar-gen"), "{text}");
    assert!(text.contains(&format!("**Parent**: {root_id}")), "{text}");

    let human_new = cli(
        &home,
        &[
            "handoff",
            "new",
            "--project",
            &project_str,
            "--goal",
            "Implement avatar pipeline",
            "--from",
            "zcode",
            "--topic",
            "other-topic",
        ],
    );
    assert_eq!(
        exit_code(&human_new),
        0,
        "stderr: {}",
        String::from_utf8_lossy(&human_new.stderr)
    );
    let text = String::from_utf8_lossy(&human_new.stdout);
    assert!(text.contains("Similar handoff(s)"), "{text}");
    assert!(text.contains(&child_id), "{text}");
}

#[test]
fn collab_bootstrap_requires_yes_then_deploys_the_skill() {
    let temp = TempDir::new().expect("tempdir");
    let home = home_with_agents(&temp, &[".codex"]);

    let planned = cli(&home, &["collab", "bootstrap", "--agents", "codex", "--json"]);
    assert_eq!(
        exit_code(&planned),
        2,
        "plan-only mode must exit 2\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&planned.stdout),
        String::from_utf8_lossy(&planned.stderr)
    );
    let payload = stdout_json(&planned);
    assert_eq!(payload["applied"], false);
    assert!(
        !home.join(".codex/skills/agenthub/SKILL.md").exists(),
        "without --yes nothing may be written"
    );

    let applied = cli(
        &home,
        &["collab", "bootstrap", "--agents", "codex", "--yes", "--json"],
    );
    assert_eq!(
        exit_code(&applied),
        0,
        "apply must succeed\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&applied.stdout),
        String::from_utf8_lossy(&applied.stderr)
    );
    let payload = stdout_json(&applied);
    assert_eq!(payload["applied"], true);
    assert_eq!(payload["skill"]["slug"], "agenthub");
    let deployed = home.join(".codex/skills/agenthub/SKILL.md");
    assert!(deployed.is_file(), "bootstrap skill must be deployed");
    let text = fs::read_to_string(deployed).expect("read deployed skill");
    assert!(text.contains("agenthub_request_change"));
}

#[test]
fn mcp_serve_stdio_answers_initialize_and_tools_list() {
    let temp = TempDir::new().expect("tempdir");
    let home = home_with_agents(&temp, &[".codex"]);

    let mut child = Command::new(env!("CARGO_BIN_EXE_agenthub"))
        .env("AGENTHUB_HOME", &home)
        .env_remove("AGENTHUB_DATA_DIR")
        .args(["mcp", "serve"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn agenthub mcp serve");
    {
        let stdin = child.stdin.as_mut().expect("stdin");
        writeln!(
            stdin,
            "{}",
            serde_json::json!({
                "jsonrpc": "2.0", "id": 1, "method": "initialize",
                "params": { "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": "cli-test" } }
            })
        )
        .expect("write initialize");
        writeln!(
            stdin,
            "{}",
            serde_json::json!({ "jsonrpc": "2.0", "method": "notifications/initialized" })
        )
        .expect("write notification");
        writeln!(
            stdin,
            "{}",
            serde_json::json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" })
        )
        .expect("write tools/list");
    }
    drop(child.stdin.take());
    let output = child.wait_with_output().expect("wait for mcp serve");
    assert!(
        output.status.success(),
        "mcp serve must exit cleanly on EOF\nstderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    let responses: Vec<Value> = stdout
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| {
            serde_json::from_str::<Value>(line)
                .unwrap_or_else(|err| panic!("stdout line is not JSON ({err}): {line}"))
        })
        .collect();
    assert_eq!(responses.len(), 2, "notification must not be answered: {responses:?}");
    assert_eq!(responses[0]["id"], 1);
    assert_eq!(responses[0]["result"]["protocolVersion"], "2025-06-18");
    assert_eq!(responses[0]["result"]["serverInfo"]["name"], "agenthub");
    let names: Vec<&str> = responses[1]["result"]["tools"]
        .as_array()
        .expect("tools")
        .iter()
        .map(|tool| tool["name"].as_str().unwrap_or_default())
        .collect();
    assert!(names.contains(&"agenthub_agents"));
    assert!(names.contains(&"agenthub_handoff_write"));
    assert!(names.contains(&"agenthub_request_change"));
}

#[test]
fn skills_validate_records_verifier_provenance_flags() {
    let temp = TempDir::new().expect("tempdir");
    let home = home_with_agents(&temp, &[".codex", ".dsh"]);
    let source = temp.path().join("skill-src");
    write_skill(&source, "cli-verify-demo");

    {
        let hub = AgentHub::open(CoreConfig::for_home(&home)).expect("open hub");
        hub.import_skill(ImportRequest {
            source: ImportSource::Folder {
                path: source.to_string_lossy().to_string(),
            },
            skill_path: None,
            version_label: None,
            notes: None,
        })
        .expect("import skill");
        hub.db()
            .record_agent_version("agent-dsh", Some("0.2.1"), "fixture")
            .expect("record dsh version");
    }

    let output = cli(
        &home,
        &[
            "skills",
            "validate",
            "cli-verify-demo",
            "--agent",
            "codex",
            "--verifier-agent",
            "dsh",
            "--role",
            "reviewed",
            "--case",
            "cross-agent review",
            "--status",
            "passed",
            "--json",
        ],
    );
    assert_eq!(
        exit_code(&output),
        0,
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let run = stdout_json(&output);
    assert_eq!(run["agentKey"], "codex");
    assert_eq!(run["verifierAgentKey"], "dsh");
    assert_eq!(run["verifierAgentName"], "DeepSeek Harness");
    assert_eq!(run["verifierAgentVersion"], "0.2.1");
    assert_eq!(run["verifierRole"], "reviewed");
    assert_eq!(run["stale"], false);
}

#[test]
fn collab_register_mcp_defines_and_distributes_the_endpoint() {
    let temp = TempDir::new().expect("tempdir");
    let home = home_with_agents(&temp, &[".codex"]);

    let dry = cli(
        &home,
        &["collab", "register-mcp", "--agents", "codex", "--dry-run", "--json"],
    );
    assert_eq!(exit_code(&dry), 2, "dry-run must plan-only exit 2");
    let payload = stdout_json(&dry);
    assert_eq!(payload["applied"], false);
    assert_eq!(payload["definitionCreated"], false);
    assert!(!home.join(".codex/config.toml").exists(), "dry-run must not write config");

    let applied = cli(
        &home,
        &["collab", "register-mcp", "--agents", "codex", "--yes", "--json"],
    );
    assert_eq!(
        exit_code(&applied),
        0,
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&applied.stdout),
        String::from_utf8_lossy(&applied.stderr)
    );
    let payload = stdout_json(&applied);
    assert_eq!(payload["applied"], true);
    assert_eq!(payload["result"]["status"], "success");
    assert_eq!(payload["server"]["name"], "agenthub");
    assert_eq!(payload["server"]["args"][0], "mcp");
    assert_eq!(payload["server"]["args"][1], "serve");
    let command = payload["server"]["command"].as_str().expect("server command");
    assert!(command.ends_with("/agenthub"), "unexpected command path: {command}");

    let config = fs::read_to_string(home.join(".codex/config.toml")).expect("read codex config");
    assert!(config.contains("[mcp_servers.agenthub]"), "{config}");
    assert!(config.contains(command), "{config}");

    let listed = cli(&home, &["mcp", "list", "--json"]);
    assert_eq!(exit_code(&listed), 0);
    let servers = stdout_json(&listed);
    assert!(
        servers
            .as_array()
            .expect("array")
            .iter()
            .any(|server| server["name"] == "agenthub" && server["command"] == command),
        "{servers}"
    );

    // Re-running is idempotent: the definition matches and the plan is a noop.
    let rerun = cli(
        &home,
        &["collab", "register-mcp", "--agents", "codex", "--yes", "--json"],
    );
    assert_eq!(exit_code(&rerun), 0);
    let payload = stdout_json(&rerun);
    assert_eq!(payload["plan"]["summary"]["noop"], 1, "{payload}");
    assert_eq!(payload["plan"]["summary"]["create"], 0, "{payload}");
}

#[test]
fn concurrent_cli_handoffs_retry_runtime_lock() {
    let temp = TempDir::new().expect("tempdir");
    let home = home_with_agents(&temp, &[".codex"]);
    let project = temp.path().join("project");
    fs::create_dir_all(&project).expect("project");
    let project_str = project.to_string_lossy().to_string();
    let added = cli(&home, &["projects", "add", &project_str, "--json"]);
    assert_eq!(
        exit_code(&added),
        0,
        "stderr: {}",
        String::from_utf8_lossy(&added.stderr)
    );

    let handles: Vec<_> = (0..10)
        .map(|i| {
            let home = home.clone();
            let project = project.clone();
            std::thread::spawn(move || {
                let project_str = project.to_string_lossy().to_string();
                let goal = format!("concurrent handoff {i}");
                let out = Command::new(env!("CARGO_BIN_EXE_agenthub"))
                    .env("AGENTHUB_HOME", &home)
                    .env_remove("AGENTHUB_DATA_DIR")
                    .args([
                        "handoff",
                        "new",
                        "--project",
                        &project_str,
                        "--from",
                        "codex",
                        "--goal",
                        &goal,
                        "--json",
                    ])
                    .output()
                    .expect("run agenthub CLI");
                (i, out)
            })
        })
        .collect();
    for handle in handles {
        let (i, out) = handle.join().expect("join CLI thread");
        assert_eq!(
            exit_code(&out),
            0,
            "handoff {i} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    let listed = cli(&home, &["handoff", "list", "--project", &project_str, "--json"]);
    assert_eq!(exit_code(&listed), 0);
    let handoffs = stdout_json(&listed);
    assert_eq!(
        handoffs.as_array().expect("handoff array").len(),
        10,
        "every concurrent handoff must be written"
    );
}
