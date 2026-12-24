//! Collaboration layer tests (L1 MCP endpoint, L2 handoffs, L3 cross-agent
//! verification). Everything runs against isolated fixture homes and fake
//! projects; no real agent directory or `~/.agenthub` is touched.

mod common;

use std::fs;
use std::path::Path;

use agenthub_core::collab;
use agenthub_core::model::*;
use agenthub_core::AgentHub;
use common::*;
use serde_json::{json, Value};

fn mcp_call(id: u64, name: &str, arguments: Value) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": "tools/call",
        "params": { "name": name, "arguments": arguments }
    })
}

fn mcp_round_trip(hub: &AgentHub, project: Option<&Path>, requests: &[Value]) -> Vec<Value> {
    let mut input = String::new();
    for request in requests {
        input.push_str(&serde_json::to_string(request).expect("serialize request"));
        input.push('\n');
    }
    let mut output = Vec::new();
    collab::serve_io(
        hub,
        project.map(Path::to_path_buf),
        std::io::Cursor::new(input),
        &mut output,
    )
    .expect("serve MCP");
    String::from_utf8(output)
        .expect("utf8")
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| serde_json::from_str::<Value>(line).expect("valid response json"))
        .collect()
}

fn tool_payload(response: &Value) -> (bool, Value) {
    let result = &response["result"];
    let is_error = result["isError"].as_bool().unwrap_or(true);
    let text = result["content"][0]["text"].as_str().unwrap_or_default();
    let payload = serde_json::from_str::<Value>(text)
        .unwrap_or_else(|_| Value::String(text.to_string()));
    (is_error, payload)
}

fn register_project(hub: &AgentHub, project: &Path) {
    hub.set_project_roots(vec![project.to_string_lossy().to_string()])
        .expect("register project root");
}

fn import_demo_skill(hub: &AgentHub, fixture: &Fixture) -> Skill {
    let source = fixture.home.join("skills-src");
    write_skill(&source, "collab-demo", "Collab demo skill", "demo body");
    hub.import_skill(ImportRequest {
        source: ImportSource::Folder {
            path: source.to_string_lossy().to_string(),
        },
        skill_path: None,
        version_label: None,
        notes: None,
    })
    .expect("import demo skill")
    .skill
}

fn handoff_request(goal: &str) -> HandoffWriteRequest {
    HandoffWriteRequest {
        id: None,
        goal: goal.to_string(),
        status: Some("in_progress".to_string()),
        from_agent: "codex".to_string(),
        to_agent: Some("zcode".to_string()),
        topic: None,
        parent_id: None,
        done: vec!["parsed config".to_string()],
        changed_files: vec!["src/lib.rs".to_string()],
        decisions: vec!["kept the existing schema".to_string()],
        open_questions: vec!["should MCP be updated too?".to_string()],
        next_steps: vec!["run the migration test".to_string()],
        verification: vec!["cargo test passed".to_string()],
    }
}

#[test]
fn handoff_create_read_list_update_and_audit() {
    let fixture = Fixture::with_agents(&[".codex"]);
    let hub = fixture.hub();
    hub.db()
        .record_agent_version("agent-codex", Some("1.2.3"), "fixture")
        .expect("record agent version");
    register_project(&hub, &fixture.project);

    let created = hub
        .handoff_write(&fixture.project.to_string_lossy(), handoff_request("Ship feature X"))
        .expect("create handoff");
    assert_eq!(created.status, "in_progress");
    assert_eq!(created.from_agent, "codex");
    assert_eq!(created.to_agent.as_deref(), Some("zcode"));
    assert_eq!(
        created.from_agent_version.as_deref(),
        Some("1.2.3"),
        "from_agent_version is captured from the recorded agent version"
    );

    let dir = collab::handoff_dir(&fixture.project);
    let json_path = dir.join(format!("{}.json", created.id));
    let md_path = dir.join(format!("{}.md", created.id));
    assert!(json_path.is_file(), "json handoff file must exist");
    let markdown = fs::read_to_string(&md_path).expect("read markdown handoff");
    assert!(markdown.contains("Ship feature X"));
    assert!(markdown.contains("## Next steps"));
    assert!(markdown.contains("src/lib.rs"));

    let listed = hub
        .handoff_list(&fixture.project.to_string_lossy())
        .expect("list handoffs");
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].id, created.id);
    assert_eq!(listed[0].goal, "Ship feature X");

    let read = hub
        .handoff_read(&fixture.project.to_string_lossy(), &created.id)
        .expect("read handoff");
    assert_eq!(read.id, created.id);
    assert_eq!(read.open_questions, vec!["should MCP be updated too?".to_string()]);

    // Update keeps the id + created_at, bumps updated_at and applies the patch.
    let update = HandoffWriteRequest {
        id: Some(created.id.clone()),
        goal: "Ship feature X".to_string(),
        status: Some("ready_for_review".to_string()),
        from_agent: "codex".to_string(),
        to_agent: Some("zcode".to_string()),
        topic: None,
        parent_id: None,
        done: vec!["parsed config".to_string(), "added tests".to_string()],
        changed_files: vec!["src/lib.rs".to_string(), "tests/collab.rs".to_string()],
        decisions: vec![],
        open_questions: vec![],
        next_steps: vec!["review the diff".to_string()],
        verification: vec![],
    };
    let updated = hub
        .handoff_write(&fixture.project.to_string_lossy(), update)
        .expect("update handoff");
    assert_eq!(updated.id, created.id);
    assert_eq!(updated.created_at, created.created_at);
    assert_eq!(updated.status, "ready_for_review");
    assert_eq!(updated.done.len(), 2);

    let events = hub.db().list_audit_events(50).expect("audit events");
    assert!(
        events
            .iter()
            .any(|event| event.event_key == "collab.handoff.write"),
        "handoff writes must be audited"
    );
}

#[test]
fn handoff_task_line_links_validation_and_filters() {
    let fixture = Fixture::with_agents(&[".codex", ".zcode", ".dsh"]);
    let hub = fixture.hub();
    register_project(&hub, &fixture.project);
    let project = fixture.project.to_string_lossy().to_string();

    let mut root_req = handoff_request("生成头像需求");
    root_req.topic = Some(" avatar-gen ".to_string());
    let root = hub.handoff_write(&project, root_req).expect("create root");
    assert_eq!(root.topic.as_deref(), Some("avatar-gen"));

    let mut child_req = handoff_request("实现头像生成");
    child_req.from_agent = "zcode".to_string();
    child_req.to_agent = Some("dsh".to_string());
    child_req.parent_id = Some(root.id.clone());
    child_req.status = Some("ready_for_review".to_string());
    let child = hub.handoff_write(&project, child_req).expect("create child");
    assert_eq!(child.parent_id.as_deref(), Some(root.id.as_str()));
    assert_eq!(
        child.topic.as_deref(),
        Some("avatar-gen"),
        "topic must inherit from the parent when omitted"
    );

    let json = fs::read_to_string(
        collab::handoff_dir(&fixture.project).join(format!("{}.json", child.id)),
    )
    .expect("read child json");
    let parsed: Value = serde_json::from_str(&json).expect("valid json");
    assert_eq!(parsed["parentId"], root.id);
    assert_eq!(parsed["topic"], "avatar-gen");
    let markdown = fs::read_to_string(
        collab::handoff_dir(&fixture.project).join(format!("{}.md", child.id)),
    )
    .expect("read child markdown");
    assert!(markdown.contains("- **Topic**: avatar-gen"), "{markdown}");
    assert!(
        markdown.contains(&format!("- **Parent**: {}", root.id)),
        "{markdown}"
    );

    let mut other_req = handoff_request("生成账单报表");
    other_req.topic = Some("billing".to_string());
    let other = hub.handoff_write(&project, other_req).expect("create other");
    let mut dup_req = handoff_request("生成头像需求");
    dup_req.topic = Some("legacy".to_string());
    dup_req.status = Some("done".to_string());
    let dup = hub.handoff_write(&project, dup_req).expect("create duplicate goal");

    assert_eq!(hub.handoff_list(&project).expect("list").len(), 4);

    let by_topic = hub
        .handoff_list_filtered(
            &project,
            &HandoffListFilter {
                topic: Some("AVATAR-GEN".to_string()),
                ..Default::default()
            },
        )
        .expect("topic filter");
    assert_eq!(by_topic.len(), 2);
    assert!(by_topic
        .iter()
        .all(|handoff| handoff.topic.as_deref() == Some("avatar-gen")));

    let by_status = hub
        .handoff_list_filtered(
            &project,
            &HandoffListFilter {
                status: Some("ready_for_review".to_string()),
                ..Default::default()
            },
        )
        .expect("status filter");
    assert_eq!(by_status.len(), 1);
    assert_eq!(by_status[0].id, child.id);

    let by_from = hub
        .handoff_list_filtered(
            &project,
            &HandoffListFilter {
                from_agent: Some("ZCODE".to_string()),
                ..Default::default()
            },
        )
        .expect("from filter");
    assert_eq!(by_from.len(), 1);
    assert_eq!(by_from[0].id, child.id);

    let by_to = hub
        .handoff_list_filtered(
            &project,
            &HandoffListFilter {
                to_agent: Some("dsh".to_string()),
                ..Default::default()
            },
        )
        .expect("to filter");
    assert_eq!(by_to.len(), 1);
    assert_eq!(by_to[0].id, child.id);

    let by_query = hub
        .handoff_list_filtered(
            &project,
            &HandoffListFilter {
                query: Some("账单".to_string()),
                ..Default::default()
            },
        )
        .expect("query filter");
    assert_eq!(by_query.len(), 1);
    assert_eq!(by_query[0].id, other.id);

    let limited = hub
        .handoff_list_filtered(
            &project,
            &HandoffListFilter {
                limit: Some(2),
                ..Default::default()
            },
        )
        .expect("limit filter");
    assert_eq!(limited.len(), 2);

    assert!(hub
        .handoff_list_filtered(
            &project,
            &HandoffListFilter {
                status: Some("shipped".to_string()),
                ..Default::default()
            },
        )
        .is_err());
    assert!(hub
        .handoff_list_filtered(
            &project,
            &HandoffListFilter {
                limit: Some(0),
                ..Default::default()
            },
        )
        .is_err());

    // Similar handoffs: exact goal matches (even across topics) and active
    // handoffs sharing the requested topic; exclude_id is never returned.
    let similar = hub
        .handoff_similar(&project, "生成头像需求", Some("legacy"), Some(&other.id))
        .expect("similar by goal");
    let similar_ids: Vec<&str> = similar.iter().map(|handoff| handoff.id.as_str()).collect();
    assert!(similar_ids.contains(&root.id.as_str()), "{similar_ids:?}");
    assert!(similar_ids.contains(&dup.id.as_str()), "{similar_ids:?}");
    assert!(!similar_ids.contains(&other.id.as_str()), "{similar_ids:?}");
    assert!(!similar_ids.contains(&child.id.as_str()), "{similar_ids:?}");

    let same_topic = hub
        .handoff_similar(&project, "完全不同的目标", Some("avatar-gen"), Some(&child.id))
        .expect("similar by topic");
    assert!(same_topic.iter().any(|handoff| handoff.id == root.id));
    assert!(
        !same_topic.iter().any(|handoff| handoff.id == child.id),
        "exclude_id must be skipped"
    );
    assert!(!same_topic.iter().any(|handoff| handoff.id == dup.id));

    // Updating without topic/parent preserves the existing task-line links.
    let mut child_update = handoff_request("实现头像生成");
    child_update.id = Some(child.id.clone());
    child_update.from_agent = "zcode".to_string();
    child_update.to_agent = Some("dsh".to_string());
    let updated = hub
        .handoff_write(&project, child_update)
        .expect("update child");
    assert_eq!(updated.parent_id.as_deref(), Some(root.id.as_str()));
    assert_eq!(updated.topic.as_deref(), Some("avatar-gen"));

    // Missing parent, self-parent and cycles are rejected without writing.
    let mut missing = handoff_request("Missing parent");
    missing.parent_id = Some("ho-missing".to_string());
    let err = hub
        .handoff_write(&project, missing)
        .expect_err("missing parent must be rejected");
    assert!(
        err.to_string().contains("does not exist"),
        "unexpected error: {err}"
    );

    let mut self_parent = handoff_request("生成头像需求");
    self_parent.id = Some(root.id.clone());
    self_parent.parent_id = Some(root.id.clone());
    let err = hub
        .handoff_write(&project, self_parent)
        .expect_err("self parent must be rejected");
    assert!(err.to_string().contains("itself"), "unexpected error: {err}");

    let mut root_cycle = handoff_request("生成头像需求");
    root_cycle.id = Some(root.id.clone());
    root_cycle.parent_id = Some(child.id.clone());
    let err = hub
        .handoff_write(&project, root_cycle)
        .expect_err("cycle must be rejected");
    assert!(err.to_string().contains("cycle"), "unexpected error: {err}");
    let unchanged = hub
        .handoff_read(&project, &root.id)
        .expect("read root after rejected cycle");
    assert!(unchanged.parent_id.is_none());
}

#[test]
fn legacy_handoff_files_without_topic_fields_still_load() {
    let fixture = Fixture::with_agents(&[".codex"]);
    let hub = fixture.hub();
    register_project(&hub, &fixture.project);
    let dir = collab::handoff_dir(&fixture.project);
    fs::create_dir_all(&dir).expect("create handoffs dir");
    let legacy = json!({
        "id": "ho-legacy",
        "goal": "old handoff",
        "status": "in_progress",
        "fromAgent": "codex",
        "toAgent": null,
        "done": [],
        "changedFiles": [],
        "decisions": [],
        "openQuestions": [],
        "nextSteps": [],
        "verification": [],
        "createdAt": "2026-01-01T00:00:00Z",
        "updatedAt": "2026-01-01T00:00:00Z"
    });
    fs::write(
        dir.join("ho-legacy.json"),
        serde_json::to_string_pretty(&legacy).expect("serialize legacy"),
    )
    .expect("write legacy handoff");
    let project = fixture.project.to_string_lossy().to_string();
    let read = hub.handoff_read(&project, "ho-legacy").expect("read legacy");
    assert!(read.topic.is_none());
    assert!(read.parent_id.is_none());
    let listed = hub.handoff_list(&project).expect("list legacy");
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].id, "ho-legacy");
    assert!(listed[0].topic.is_none());
    assert!(listed[0].parent_id.is_none());
}

#[test]
fn handoff_requires_registered_project_and_rejects_bad_ids() {
    let fixture = Fixture::with_agents(&[".codex"]);
    let hub = fixture.hub();
    let project = fixture.project.to_string_lossy().to_string();

    let err = hub
        .handoff_write(&project, handoff_request("Unregistered"))
        .expect_err("unregistered project must be refused");
    assert!(
        err.to_string().contains("not registered"),
        "unexpected error: {err}"
    );
    assert!(
        !fixture.project.join(".agenthub").exists(),
        "refused write must not create project files"
    );
    assert!(hub.handoff_list(&project).is_err());

    register_project(&hub, &fixture.project);
    let mut bad = handoff_request("Traversal");
    bad.id = Some("../evil".to_string());
    let err = hub
        .handoff_write(&project, bad)
        .expect_err("path traversal id must be refused");
    assert!(err.to_string().contains("handoff id"), "unexpected error: {err}");
    assert!(
        hub.handoff_read(&project, "../evil").is_err(),
        "reading with a traversal id must be refused"
    );

    let mut invalid_status = handoff_request("Bad status");
    invalid_status.status = Some("shipped".to_string());
    assert!(hub.handoff_write(&project, invalid_status).is_err());
    let mut empty_goal = handoff_request("   ");
    empty_goal.status = None;
    assert!(hub.handoff_write(&project, empty_goal).is_err());
}

#[test]
fn mcp_initialize_tools_list_and_notifications() {
    let fixture = Fixture::new();
    let hub = fixture.hub();
    let responses = mcp_round_trip(
        &hub,
        None,
        &[
            json!({
                "jsonrpc": "2.0", "id": 1, "method": "initialize",
                "params": { "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": "test" } }
            }),
            // Notification: must not produce a response.
            json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }),
            json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" }),
            json!({ "jsonrpc": "2.0", "id": 3, "method": "ping" }),
        ],
    );
    assert_eq!(responses.len(), 3, "notification must not be answered: {responses:?}");
    assert_eq!(responses[0]["id"], 1);
    assert_eq!(responses[0]["result"]["protocolVersion"], "2025-06-18");
    assert_eq!(responses[0]["result"]["serverInfo"]["name"], "agenthub");
    assert!(responses[0]["result"]["capabilities"]["tools"].is_object());

    let names: Vec<&str> = responses[1]["result"]["tools"]
        .as_array()
        .expect("tools")
        .iter()
        .map(|tool| tool["name"].as_str().unwrap_or_default())
        .collect();
    for expected in [
        "agenthub_agents",
        "agenthub_capabilities",
        "agenthub_health",
        "agenthub_handoff_write",
        "agenthub_handoff_read",
        "agenthub_request_change",
    ] {
        assert!(names.contains(&expected), "missing tool {expected}: {names:?}");
    }
    let tools = responses[1]["result"]["tools"].as_array().expect("tools");
    let write_tool = tools
        .iter()
        .find(|tool| tool["name"] == "agenthub_handoff_write")
        .expect("write tool");
    assert!(write_tool["inputSchema"]["properties"]["topic"].is_object());
    assert!(write_tool["inputSchema"]["properties"]["parent_id"].is_object());
    let read_tool = tools
        .iter()
        .find(|tool| tool["name"] == "agenthub_handoff_read")
        .expect("read tool");
    for filter in ["status", "from_agent", "to_agent", "topic", "query", "limit"] {
        assert!(
            read_tool["inputSchema"]["properties"][filter].is_object(),
            "read tool missing filter {filter}: {read_tool}"
        );
    }
    assert_eq!(responses[2]["result"], json!({}));
}

#[test]
fn mcp_handoff_task_line_filters_and_similar_hint() {
    let fixture = Fixture::with_agents(&[".codex"]);
    let hub = fixture.hub();
    register_project(&hub, &fixture.project);

    let first = mcp_round_trip(
        &hub,
        Some(&fixture.project),
        &[mcp_call(
            1,
            "agenthub_handoff_write",
            json!({
                "goal": "Avatar generation request",
                "from_agent": "codex",
                "to_agent": "zcode",
                "topic": "avatar-gen"
            }),
        )],
    );
    let (is_error, root) = tool_payload(&first[0]);
    assert!(!is_error, "{root}");
    let root_id = root["id"].as_str().expect("root id").to_string();
    assert_eq!(root["topic"], "avatar-gen");
    assert_eq!(root["similarHandoffs"], json!([]));

    let responses = mcp_round_trip(
        &hub,
        Some(&fixture.project),
        &[
            mcp_call(
                1,
                "agenthub_handoff_write",
                json!({
                    "goal": "Implement avatar pipeline",
                    "from_agent": "zcode",
                    "parent_id": root_id
                }),
            ),
            mcp_call(2, "agenthub_handoff_read", json!({ "topic": "avatar-gen" })),
            mcp_call(3, "agenthub_handoff_read", json!({ "query": "pipeline", "limit": 1 })),
            mcp_call(4, "agenthub_handoff_read", json!({ "limit": 0 })),
            mcp_call(5, "agenthub_handoff_read", json!({ "limit": "nope" })),
            mcp_call(
                6,
                "agenthub_handoff_write",
                json!({ "goal": "Orphan", "from_agent": "codex", "parent_id": "ho-missing" }),
            ),
        ],
    );

    let (is_error, child) = tool_payload(&responses[0]);
    assert!(!is_error, "{child}");
    assert_eq!(child["topic"], "avatar-gen", "topic inherits from parent: {child}");
    assert_eq!(child["parentId"], root_id);
    let similar = child["similarHandoffs"].as_array().expect("similarHandoffs");
    assert!(
        similar.iter().any(|item| item["id"] == root_id && item["topic"] == "avatar-gen"),
        "active same-topic handoff must be suggested: {child}"
    );

    let (is_error, listed) = tool_payload(&responses[1]);
    assert!(!is_error, "{listed}");
    assert_eq!(listed["count"], 2, "{listed}");
    assert!(listed["handoffs"]
        .as_array()
        .expect("handoffs")
        .iter()
        .all(|item| item["topic"] == "avatar-gen"));

    let (is_error, queried) = tool_payload(&responses[2]);
    assert!(!is_error, "{queried}");
    assert_eq!(queried["count"], 1, "{queried}");
    assert_eq!(queried["handoffs"][0]["goal"], "Implement avatar pipeline");

    let (is_error, zero_limit) = tool_payload(&responses[3]);
    assert!(is_error, "limit=0 must be a tool error: {zero_limit}");
    assert!(zero_limit.to_string().contains("limit"), "{zero_limit}");
    let (is_error, bad_limit) = tool_payload(&responses[4]);
    assert!(is_error, "non-numeric limit must be a tool error: {bad_limit}");
    assert!(bad_limit.to_string().contains("limit"), "{bad_limit}");
    let (is_error, orphan) = tool_payload(&responses[5]);
    assert!(is_error, "missing parent must be a tool error: {orphan}");
    assert!(orphan.to_string().contains("does not exist"), "{orphan}");
}

#[test]
fn mcp_read_tools_report_agents_capabilities_and_health() {
    let fixture = Fixture::with_agents(&[".codex"]);
    let hub = fixture.hub();
    let skill = import_demo_skill(&hub, &fixture);

    let responses = mcp_round_trip(
        &hub,
        None,
        &[
            mcp_call(1, "agenthub_agents", json!({})),
            mcp_call(2, "agenthub_capabilities", json!({ "query": "collab-demo" })),
            mcp_call(3, "agenthub_health", json!({ "capability_id": skill.slug })),
        ],
    );
    assert_eq!(responses.len(), 3);

    let (is_error, agents) = tool_payload(&responses[0]);
    assert!(!is_error, "{agents}");
    assert!(
        agents["agents"]
            .as_array()
            .expect("agents")
            .iter()
            .any(|agent| agent["key"] == "codex" && agent["supportLevel"] == "l4"),
        "codex must be listed with its support level: {agents}"
    );

    let (is_error, capabilities) = tool_payload(&responses[1]);
    assert!(!is_error, "{capabilities}");
    assert_eq!(capabilities["count"], 1, "{capabilities}");
    assert_eq!(capabilities["skills"][0]["slug"], "collab-demo");

    let (is_error, health) = tool_payload(&responses[2]);
    assert!(!is_error, "{health}");
    assert_eq!(health["slug"], "collab-demo");
    assert!(health["status"].is_string(), "health status missing: {health}");

    // Every tool call is audited.
    let events = hub.db().list_audit_events(100).expect("audit");
    let tool_calls: Vec<&str> = events
        .iter()
        .filter(|event| event.event_key == "collab.tool.call")
        .map(|event| event.event_json_redacted.as_str())
        .collect();
    assert_eq!(tool_calls.len(), 3, "three tool calls expected: {tool_calls:?}");
    assert!(tool_calls.iter().any(|detail| detail.contains("agenthub_agents")));
}

#[test]
fn mcp_handoff_tools_use_registered_project_and_default_project() {
    let fixture = Fixture::with_agents(&[".codex"]);
    let hub = fixture.hub();
    register_project(&hub, &fixture.project);

    // No default project and no project argument → tool error, not a crash.
    let responses = mcp_round_trip(
        &hub,
        None,
        &[mcp_call(
            1,
            "agenthub_handoff_write",
            json!({ "goal": "No project", "from_agent": "codex" }),
        )],
    );
    let (is_error, payload) = tool_payload(&responses[0]);
    assert!(is_error, "missing project must be a tool error: {payload}");

    // Server started with a default project: project argument is optional.
    let responses = mcp_round_trip(
        &hub,
        Some(&fixture.project),
        &[
            mcp_call(
                1,
                "agenthub_handoff_write",
                json!({
                    "goal": "Continue the refactor",
                    "from_agent": "codex",
                    "to_agent": "zcode",
                    "next_steps": ["run the tests"],
                    "changed_files": ["src/refactor.rs"]
                }),
            ),
            mcp_call(2, "agenthub_handoff_read", json!({})),
        ],
    );
    let (is_error, handoff) = tool_payload(&responses[0]);
    assert!(!is_error, "{handoff}");
    let id = handoff["id"].as_str().expect("handoff id").to_string();
    assert_eq!(handoff["goal"], "Continue the refactor");
    assert_eq!(handoff["nextSteps"][0], "run the tests");
    assert_eq!(handoff["changedFiles"][0], "src/refactor.rs");

    let (is_error, listed) = tool_payload(&responses[1]);
    assert!(!is_error, "{listed}");
    assert_eq!(listed["count"], 1, "{listed}");
    assert_eq!(listed["handoffs"][0]["id"], id);

    let responses = mcp_round_trip(
        &hub,
        Some(&fixture.project),
        &[mcp_call(1, "agenthub_handoff_read", json!({ "id": id }))],
    );
    let (is_error, read) = tool_payload(&responses[0]);
    assert!(!is_error, "{read}");
    assert_eq!(read["goal"], "Continue the refactor");
    assert!(fixture
        .project
        .join(".agenthub/handoffs")
        .join(format!("{id}.md"))
        .is_file());
}

#[test]
fn mcp_request_change_plans_without_applying_or_approving() {
    let fixture = Fixture::with_agents(&[".codex"]);
    let hub = fixture.hub();
    let skill = import_demo_skill(&hub, &fixture);
    let codex_id = hub
        .list_agents()
        .expect("agents")
        .into_iter()
        .find(|agent| agent.key == "codex")
        .expect("codex")
        .id;

    let server = hub
        .mcp_upsert(McpUpsertRequest {
            id: None,
            name: "collab-demo-mcp".to_string(),
            description: None,
            transport: McpTransport::Stdio,
            command: Some("/usr/bin/true".to_string()),
            args: Vec::new(),
            url: None,
            headers: Default::default(),
            env_keys: Vec::new(),
            credential_refs: Vec::new(),
        })
        .expect("upsert mcp");

    let responses = mcp_round_trip(
        &hub,
        None,
        &[
            mcp_call(
                1,
                "agenthub_request_change",
                json!({ "kind": "install_skill", "skill": skill.slug, "agents": ["codex"] }),
            ),
            mcp_call(
                2,
                "agenthub_request_change",
                json!({ "kind": "distribute_mcp", "server_id": server.name, "agents": ["codex"] }),
            ),
            mcp_call(
                3,
                "agenthub_request_change",
                json!({ "kind": "nope", "agents": ["codex"] }),
            ),
            json!({ "jsonrpc": "2.0", "id": 4, "method": "tools/call", "params": { "name": "nope_tool", "arguments": {} } }),
            json!({ "jsonrpc": "2.0", "id": 5, "method": "no/such/method" }),
        ],
    );

    let (is_error, plan) = tool_payload(&responses[0]);
    assert!(!is_error, "{plan}");
    assert_eq!(plan["approvalRequired"], true);
    assert_eq!(plan["approvalState"], "none");
    assert!(!plan["planHash"].as_str().unwrap_or_default().is_empty());
    let steps = plan["nextSteps"].as_array().expect("next steps");
    assert!(
        steps
            .iter()
            .any(|step| step.as_str().unwrap_or_default().contains("--plan-hash")),
        "approval hint must use the real CLI flag: {steps:?}"
    );
    let install_op = plan["operationId"].as_str().expect("operation id").to_string();
    assert!(
        !fixture.home.join(".codex/skills/collab-demo").exists(),
        "request_change must not write the agent directory"
    );

    let (is_error, mcp_plan) = tool_payload(&responses[1]);
    assert!(!is_error, "{mcp_plan}");
    assert_eq!(mcp_plan["approvalRequired"], true);
    assert!(
        !fixture.home.join(".codex/config.toml").exists(),
        "request_change must not write the MCP config"
    );

    let (is_error, bad_kind) = tool_payload(&responses[2]);
    assert!(is_error, "unknown kind must be a tool error: {bad_kind}");
    let (is_error, unknown_tool) = tool_payload(&responses[3]);
    assert!(is_error, "unknown tool must be a tool error: {unknown_tool}");
    assert_eq!(responses[4]["error"]["code"], -32601);

    // The plan is persisted in `planned` state and still needs a human.
    let operations = hub.list_operations(20).expect("operations");
    let operation = operations
        .iter()
        .find(|operation| operation.id == install_op)
        .unwrap_or_else(|| panic!("planned operation {install_op} missing"));
    assert_eq!(operation.status.as_str(), "planned");
    assert!(
        hub.db()
            .list_audit_events(100)
            .expect("audit")
            .iter()
            .any(|event| event.event_key == "collab.tool.call"),
        "tool calls must be audited"
    );
    // The plan targets the real codex agent id.
    assert!(plan["items"]
        .as_array()
        .expect("items")
        .iter()
        .any(|item| item["agentKey"] == "codex"));
    let _ = codex_id;
}

#[test]
fn bootstrap_skill_is_imported_idempotently_and_deploys_via_plan_apply() {
    let fixture = Fixture::with_agents(&[".codex"]);
    let hub = fixture.hub();
    let first = hub.collab_bootstrap_skill().expect("bootstrap skill");
    let second = hub.collab_bootstrap_skill().expect("bootstrap skill again");
    assert_eq!(first.id, second.id, "bootstrap import must be idempotent");
    assert_eq!(first.slug, "agenthub");

    let codex_id = hub
        .list_agents()
        .expect("agents")
        .into_iter()
        .find(|agent| agent.key == "codex")
        .expect("codex")
        .id;
    let plan = hub
        .plan_install(InstallRequest {
            capability_id: first.id.clone(),
            version_id: None,
            agent_ids: vec![codex_id],
            strategy: Some(InstallStrategy::Copy),
            force: false,
        })
        .expect("plan bootstrap install");
    assert_eq!(plan.summary.create, 1, "{plan:?}");
    let result = hub
        .apply_operation(&plan.operation_id, false)
        .expect("apply bootstrap install");
    assert_eq!(result.status, OperationStatus::Success, "{result:?}");
    let deployed = fixture.home.join(".codex/skills/agenthub/SKILL.md");
    assert!(deployed.is_file(), "bootstrap skill must be deployed");
    let text = fs::read_to_string(deployed).expect("read deployed skill");
    assert!(text.contains("agenthub_request_change"));
    assert!(text.contains("Never edit another agent's config"));
    let cli_reference = fixture
        .home
        .join(".codex/skills/agenthub/references/cli.md");
    assert!(
        cli_reference.is_file(),
        "bootstrap skill must deploy references/cli.md"
    );
    let cli_text = fs::read_to_string(cli_reference).expect("read cli reference");
    assert!(cli_text.contains("operations approve"));
    assert!(cli_text.contains("--plan-hash"));
    let change_flow = fixture
        .home
        .join(".codex/skills/agenthub/references/change-flow.md");
    assert!(
        change_flow.is_file(),
        "bootstrap skill must deploy references/change-flow.md"
    );
    let change_flow_text = fs::read_to_string(change_flow).expect("read change flow");
    assert!(change_flow_text.contains("agenthub_request_change"));
}

#[test]
fn cross_agent_validation_provenance_and_staleness() {
    let fixture = Fixture::with_agents(&[".codex", ".dsh"]);
    let hub = fixture.hub();
    let skill = import_demo_skill(&hub, &fixture);
    let agents = hub.list_agents().expect("agents");
    let codex_id = agents
        .iter()
        .find(|agent| agent.key == "codex")
        .expect("codex")
        .id
        .clone();
    let dsh_id = agents
        .iter()
        .find(|agent| agent.key == "dsh")
        .expect("dsh")
        .id
        .clone();

    // Install the skill on codex (the target agent of the validation).
    let plan = hub
        .plan_install(InstallRequest {
            capability_id: skill.id.clone(),
            version_id: None,
            agent_ids: vec![codex_id.clone()],
            strategy: Some(InstallStrategy::Copy),
            force: false,
        })
        .expect("plan install");
    hub.apply_operation(&plan.operation_id, false)
        .expect("apply install");

    // DSH is the verifier; capture its version at evidence time.
    hub.db()
        .record_agent_version(&dsh_id, Some("0.2.1"), "fixture")
        .expect("record verifier version");
    let run = hub
        .record_validation(ValidationRequest {
            capability_id: skill.id.clone(),
            version_id: None,
            agent_id: Some(codex_id.clone()),
            kind: Some("manual".to_string()),
            status: "passed".to_string(),
            case_name: "reviewed the migration".to_string(),
            notes: Some("DSH reviewed".to_string()),
            evidence: Some("transcript://dsh/review".to_string()),
            verifier_agent_id: Some(dsh_id.clone()),
            verifier_role: Some("reviewed".to_string()),
        })
        .expect("record cross-agent validation");
    assert_eq!(run.verifier_agent_key.as_deref(), Some("dsh"));
    assert_eq!(run.verifier_agent_name.as_deref(), Some("DeepSeek Harness"));
    assert_eq!(run.verifier_agent_version.as_deref(), Some("0.2.1"));
    assert_eq!(run.verifier_role, "reviewed");
    assert!(!run.stale);

    // Fresh evidence counts: the target agent is verified.
    let health = hub.skill_health(&skill.id).expect("health before upgrade");
    assert_eq!(health.status, HealthState::Verified, "{:?}", health.reasons);
    assert_eq!(
        hub.db()
            .count_stale_validations_for_verifier(&dsh_id, Some("0.2.1"))
            .expect("stale count"),
        0
    );

    // Verifier agent upgrades: evidence becomes stale and no longer verifies.
    hub.db()
        .record_agent_version(&dsh_id, Some("0.3.0"), "fixture")
        .expect("record upgraded verifier version");
    let runs = hub.list_validations(&skill.id, 10).expect("validations");
    let stale_run = runs
        .iter()
        .find(|candidate| candidate.id == run.id)
        .expect("run present");
    assert!(stale_run.stale, "run must be stale after verifier upgrade");
    let health = hub.skill_health(&skill.id).expect("health after upgrade");
    assert_eq!(health.status, HealthState::Unverified, "{:?}", health.reasons);
    assert!(
        health.reasons.iter().any(|reason| reason.contains("过期验收证据")),
        "stale evidence must be explained: {:?}",
        health.reasons
    );
    assert_eq!(
        hub.db()
            .count_stale_validations_for_verifier(&dsh_id, Some("0.3.0"))
            .expect("stale count"),
        1
    );
    assert_eq!(
        hub.db()
            .count_stale_validations_for_verifier(&dsh_id, None)
            .expect("stale count with unknown current version"),
        0,
        "unknown current version must never be treated as stale"
    );

    // Invalid verifier role and unknown verifier are rejected.
    let bad_role = hub.record_validation(ValidationRequest {
        capability_id: skill.id.clone(),
        version_id: None,
        agent_id: Some(codex_id),
        kind: None,
        status: "passed".to_string(),
        case_name: "bad role".to_string(),
        notes: None,
        evidence: None,
        verifier_agent_id: Some(dsh_id),
        verifier_role: Some("approved".to_string()),
    });
    assert!(bad_role.is_err(), "unknown verifier role must be rejected");
    let missing_verifier = hub.record_validation(ValidationRequest {
        capability_id: skill.id,
        version_id: None,
        agent_id: None,
        kind: None,
        status: "passed".to_string(),
        case_name: "missing verifier".to_string(),
        notes: None,
        evidence: None,
        verifier_agent_id: Some("agent-does-not-exist".to_string()),
        verifier_role: None,
    });
    assert!(missing_verifier.is_err(), "unknown verifier agent must be rejected");
}

#[test]
fn handoff_limits_reject_oversized_fields() {
    let fixture = Fixture::with_agents(&[".codex"]);
    let hub = fixture.hub();
    register_project(&hub, &fixture.project);
    let project = fixture.project.to_string_lossy().to_string();

    let mut request = handoff_request("ok");
    request.goal = "x".repeat(collab::MAX_GOAL_CHARS + 1);
    let err = hub.handoff_write(&project, request).expect_err("oversized goal");
    assert!(err.to_string().contains("goal exceeds"), "{err}");

    let mut request = handoff_request("ok");
    request.from_agent = "a".repeat(collab::MAX_AGENT_CHARS + 1);
    assert!(hub.handoff_write(&project, request).is_err());

    let mut request = handoff_request("ok");
    request.next_steps = vec!["step".to_string(); collab::MAX_LIST_ITEMS + 1];
    let err = hub.handoff_write(&project, request).expect_err("too many items");
    assert!(err.to_string().contains("too many items"), "{err}");

    let mut request = handoff_request("ok");
    request.decisions = vec!["d".repeat(collab::MAX_ITEM_CHARS + 1)];
    assert!(hub.handoff_write(&project, request).is_err());

    // Individually valid fields whose serialized handoff exceeds the total cap.
    let mut request = handoff_request("ok");
    request.verification = vec!["v".repeat(1500); 200];
    let err = hub.handoff_write(&project, request).expect_err("oversized total handoff");
    assert!(err.to_string().contains("too large") || err.to_string().contains("too many"), "{err}");

    // Boundary value is accepted.
    let mut request = handoff_request(&"g".repeat(collab::MAX_GOAL_CHARS));
    request.from_agent = "codex".to_string();
    let ok = hub.handoff_write(&project, request).expect("boundary goal accepted");
    assert_eq!(ok.goal.chars().count(), collab::MAX_GOAL_CHARS);
}

#[test]
fn handoff_refuses_symlinked_project_directories_and_files() {
    use std::os::unix::fs::symlink;

    // Case 1: `.agenthub` itself is a symlink pointing outside the project.
    let fixture = Fixture::with_agents(&[".codex"]);
    let hub = fixture.hub();
    register_project(&hub, &fixture.project);
    let project = fixture.project.to_string_lossy().to_string();
    let outside = fixture.home.join("outside-one");
    fs::create_dir_all(&outside).expect("outside");
    symlink(&outside, fixture.project.join(".agenthub")).expect("symlink .agenthub");
    let err = hub
        .handoff_write(&project, handoff_request("symlink .agenthub"))
        .expect_err("symlinked .agenthub must be rejected");
    assert!(matches!(err, agenthub_core::Error::Blocked(_)), "{err}");
    assert_eq!(fs::read_dir(&outside).expect("read outside").count(), 0);
    assert!(
        hub.handoff_list(&project).is_err(),
        "list must refuse a symlinked .agenthub"
    );

    // Case 2: real `.agenthub`, `handoffs` symlink escapes the project.
    let fixture = Fixture::with_agents(&[".codex"]);
    let hub = fixture.hub();
    register_project(&hub, &fixture.project);
    let project = fixture.project.to_string_lossy().to_string();
    fs::create_dir_all(fixture.project.join(".agenthub")).expect(".agenthub");
    let outside = fixture.home.join("outside-two");
    fs::create_dir_all(&outside).expect("outside");
    symlink(&outside, fixture.project.join(".agenthub/handoffs")).expect("symlink handoffs");
    let err = hub
        .handoff_write(&project, handoff_request("symlink handoffs"))
        .expect_err("symlinked handoffs must be rejected");
    assert!(matches!(err, agenthub_core::Error::Blocked(_)), "{err}");
    assert_eq!(fs::read_dir(&outside).expect("read outside").count(), 0);
    assert!(
        hub.handoff_list(&project).is_err(),
        "list must refuse symlinked handoffs"
    );

    // Case 3: a symlinked handoff file inside a real directory is neither read nor listed.
    let fixture = Fixture::with_agents(&[".codex"]);
    let hub = fixture.hub();
    register_project(&hub, &fixture.project);
    let project = fixture.project.to_string_lossy().to_string();
    let dir = fixture.project.join(".agenthub/handoffs");
    fs::create_dir_all(&dir).expect("handoff dir");
    let outside_file = fixture.home.join("secret.json");
    fs::write(
        &outside_file,
        br#"{"id":"ho-secret","goal":"should not be read"}"#,
    )
    .expect("secret");
    symlink(&outside_file, dir.join("ho-secret.json")).expect("symlink file");
    assert!(
        hub.handoff_read(&project, "ho-secret").is_err(),
        "symlinked handoff file must be refused"
    );
    let listed = hub.handoff_list(&project).expect("list");
    assert!(
        listed.is_empty(),
        "symlinked handoff file must not be listed: {listed:?}"
    );
}

#[test]
fn mcp_oversized_message_is_rejected_and_stream_continues() {
    let fixture = Fixture::new();
    let hub = fixture.hub();
    let huge = json!({ "jsonrpc": "2.0", "id": 1, "method": "ping", "pad": "x".repeat(collab::MAX_MCP_MESSAGE_BYTES + 64) });
    let responses = mcp_round_trip(
        &hub,
        None,
        &[huge, json!({ "jsonrpc": "2.0", "id": 2, "method": "ping" })],
    );
    assert_eq!(responses.len(), 2, "{responses:?}");
    assert_eq!(responses[0]["id"], Value::Null);
    assert_eq!(responses[0]["error"]["code"], -32600);
    assert_eq!(responses[1]["id"], 2);
    assert_eq!(responses[1]["result"], json!({}));
}

#[test]
fn mcp_protocol_version_negotiation() {
    let fixture = Fixture::new();
    let hub = fixture.hub();
    let responses = mcp_round_trip(
        &hub,
        None,
        &[
            json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": { "protocolVersion": "2099-99-99", "capabilities": {}, "clientInfo": { "name": "test" } } }),
            json!({ "jsonrpc": "2.0", "id": 2, "method": "initialize", "params": { "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": "test" } } }),
        ],
    );
    assert_eq!(
        responses[0]["result"]["protocolVersion"],
        collab::DEFAULT_PROTOCOL_VERSION,
        "unsupported protocol version must be negotiated down: {responses:?}"
    );
    assert_eq!(responses[1]["result"]["protocolVersion"], "2025-06-18");
}

#[test]
fn handoff_write_rolls_back_json_when_markdown_write_fails() {
    let fixture = Fixture::with_agents(&[".codex"]);
    let hub = fixture.hub();
    register_project(&hub, &fixture.project);
    let project = fixture.project.to_string_lossy().to_string();
    let created = hub
        .handoff_write(&project, handoff_request("original goal"))
        .expect("create handoff");
    let md_path = collab::handoff_dir(&fixture.project).join(format!("{}.md", created.id));
    fs::remove_file(&md_path).expect("remove md");
    fs::create_dir(&md_path).expect("replace md with a directory to force the write to fail");

    let mut update = handoff_request("updated goal");
    update.id = Some(created.id.clone());
    let err = hub
        .handoff_write(&project, update)
        .expect_err("markdown write must fail and roll back");
    assert!(err.to_string().contains("directory") || err.to_string().contains("refusing"), "{err}");

    let json_path = collab::handoff_dir(&fixture.project).join(format!("{}.json", created.id));
    let on_disk: Handoff = serde_json::from_str(&fs::read_to_string(&json_path).expect("read json"))
        .expect("valid handoff json");
    assert_eq!(on_disk.goal, "original goal", "JSON must be rolled back");
    let read = hub.handoff_read(&project, &created.id).expect("read handoff");
    assert_eq!(read.goal, "original goal");
    fs::remove_dir(&md_path).expect("cleanup md directory");
}

#[test]
fn atomic_write_refuses_to_overwrite_a_directory() {
    let temp = tempfile::tempdir().expect("tempdir");
    let target = temp.path().join("target");
    fs::create_dir(&target).expect("create target dir");
    let err = agenthub_core::util::atomic_write(&target, b"payload")
        .expect_err("atomic_write must refuse a directory target");
    assert!(err.to_string().contains("refusing"), "{err}");
    assert!(target.is_dir(), "directory must remain a directory");
}

#[test]
fn mcp_retries_when_runtime_lock_is_briefly_held() {
    use agenthub_core::runtime::{acquire, RuntimeKind};
    let fixture = Fixture::with_agents(&[".codex"]);
    let hub = fixture.hub();
    register_project(&hub, &fixture.project);
    let data_dir = hub.config().data_dir.clone();
    let (tx, rx) = std::sync::mpsc::channel();
    let holder = std::thread::spawn(move || {
        let guard = acquire(&data_dir, RuntimeKind::Process).expect("hold runtime lock");
        tx.send(()).expect("signal lock held");
        std::thread::sleep(std::time::Duration::from_millis(150));
        drop(guard);
    });
    rx.recv().expect("lock holder signalled");
    let responses = mcp_round_trip(
        &hub,
        Some(&fixture.project),
        &[mcp_call(
            1,
            "agenthub_handoff_write",
            json!({ "goal": "retry after lock", "from_agent": "codex" }),
        )],
    );
    holder.join().expect("lock holder join");
    let (is_error, payload) = tool_payload(&responses[0]);
    assert!(!is_error, "tool call should succeed after retrying the blocked lock: {payload}");
    assert_eq!(payload["goal"], "retry after lock");
    let events = hub.db().list_audit_events(50).expect("audit");
    assert!(
        events.iter().any(|event| event.event_key == "collab.tool.call"),
        "audit must be written once the lock is free"
    );
}

#[test]
fn mcp_audit_retries_under_short_lock_contention() {
    use agenthub_core::runtime::{acquire, RuntimeKind};
    let fixture = Fixture::with_agents(&[".codex"]);
    let hub = fixture.hub();
    let data_dir = hub.config().data_dir.clone();
    let (tx, rx) = std::sync::mpsc::channel();
    let holder = std::thread::spawn(move || {
        let guard = acquire(&data_dir, RuntimeKind::Process).expect("hold runtime lock");
        tx.send(()).expect("signal lock held");
        std::thread::sleep(std::time::Duration::from_millis(80));
        drop(guard);
    });
    rx.recv().expect("lock holder signalled");
    let responses = mcp_round_trip(
        &hub,
        None,
        &[mcp_call(1, "agenthub_agents", json!({}))],
    );
    holder.join().expect("lock holder join");
    let (is_error, _) = tool_payload(&responses[0]);
    assert!(!is_error, "read tool must not fail while the lock is held");
    let events = hub.db().list_audit_events(50).expect("audit");
    assert!(
        events.iter().any(|event| event.event_key == "collab.tool.call"),
        "audit retry should record the tool call after a short lock contention"
    );
}
