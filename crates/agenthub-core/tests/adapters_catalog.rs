//! Conformance tests for the declarative adapter catalog (P0–P2) plus
//! end-to-end MCP distribution checks for the newly supported agents.
//!
//! Every fixture is isolated in a temporary home; nothing here touches the
//! real user home or `/Applications`.

mod common;

use std::collections::HashSet;
use std::fs;

use agenthub_core::adapters::declarative::SPECS;
use agenthub_core::adapters::{all_adapters, find_adapter};
use agenthub_core::model::*;
use common::*;

fn test_agent_id(hub: &agenthub_core::AgentHub, key: &str) -> String {
    hub.list_agents()
        .expect("agents")
        .into_iter()
        .find(|agent| agent.key == key)
        .unwrap_or_else(|| panic!("missing agent {key}"))
        .id
}

#[test]
fn catalog_has_unique_keys_and_ids_and_supported_mcp_formats() {
    let adapters = all_adapters();
    assert!(
        adapters.len() >= 39,
        "expected the 11 original + 28 declarative adapters, got {}",
        adapters.len()
    );

    let mut keys = HashSet::new();
    let mut ids = HashSet::new();
    for adapter in &adapters {
        assert!(keys.insert(adapter.key()), "duplicate adapter key: {}", adapter.key());
        assert!(ids.insert(adapter.id()), "duplicate adapter id: {}", adapter.id());
        assert!(!adapter.name().trim().is_empty());
        assert!(!adapter.vendor().trim().is_empty());
        assert!(
            adapter.key().chars().all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '-' || ch == '_'),
            "adapter key should be stable lowercase: {}",
            adapter.key()
        );

        let home = std::path::Path::new("/nonexistent-home");
        for target in adapter.mcp_target_specs(home)
            .into_iter()
            .chain(adapter.project_mcp_target_specs(home))
        {
            assert!(
                target.format.starts_with("json:") || target.format == "toml:mcp_servers",
                "{} declares unsupported MCP format {}",
                adapter.key(),
                target.format
            );
            assert!(
                !target.transports.is_empty(),
                "{} declares an MCP target without transports",
                adapter.key()
            );
        }

        if !adapter.mcp_target_specs(home).is_empty() {
            assert!(
                adapter.support_level() >= SupportLevel::L3,
                "{} declares MCP but its level is {:?}",
                adapter.key(),
                adapter.support_level()
            );
        }
        if !adapter.install_roots(home).is_empty() {
            assert!(
                adapter.support_level() >= SupportLevel::L2,
                "{} can deploy skills but its level is {:?}",
                adapter.key(),
                adapter.support_level()
            );
            for install_root in adapter.install_roots(home) {
                assert!(
                    adapter.skill_roots(home).iter().any(|root| root == &install_root),
                    "{} install root {} is not among its skill roots",
                    adapter.key(),
                    install_root.display()
                );
            }
        } else {
            assert!(
                adapter.support_level() <= SupportLevel::L1,
                "{} has no install root but claims {:?}",
                adapter.key(),
                adapter.support_level()
            );
        }
    }
}

#[test]
fn p0_p1_p2_expected_agents_are_registered() {
    let expected = [
        // P0
        "gemini-cli",
        "opencode",
        "copilot-cli",
        "cline",
        "goose",
        "crush",
        "kimi-code",
        "minimax-code",
        "codebuddy",
        "qoder",
        "qoder-cn",
        "qwen-code",
        "iflow",
        // P1
        "antigravity",
        "grok-build",
        "pi",
        "omp",
        "hermes",
        "openclaw",
        "windsurf",
        "kiro",
        "droid",
        "amp",
        "openhands",
        "warp",
        "kilo-code",
        "roo-code",
        "continue",
        // P2
        "agents-shared",
    ];
    let registered: HashSet<&str> = all_adapters().iter().map(|adapter| adapter.key()).collect();
    for key in expected {
        assert!(registered.contains(key), "adapter {key} is not registered");
    }
}

#[test]
fn every_declarative_spec_detects_from_its_declared_layout() {
    for spec in SPECS {
        let fixture = Fixture::with_agents(&[]);
        if let Some(detect_dir) = spec.detect_dirs.first() {
            fs::create_dir_all(fixture.home.join(detect_dir)).expect("create detect dir");
        }
        if let Some(install_root) = spec.install_roots.first() {
            fs::create_dir_all(fixture.home.join(install_root)).expect("create install root");
        }
        let adapter = find_adapter(spec.key).expect("declarative adapter registered");
        assert_eq!(adapter.id(), spec.id);
        assert_eq!(adapter.name(), spec.name);

        let detection = adapter.detect(&fixture.home);
        assert_ne!(
            detection.status,
            AgentStatus::NotInstalled,
            "{} should detect from its own layout",
            spec.key
        );
        assert!(
            !detection.evidence.is_empty(),
            "{} detection must provide concrete evidence",
            spec.key
        );
        if spec.verified {
            assert_eq!(detection.status, AgentStatus::Installed, "{}", spec.key);
            assert_eq!(adapter.support_level(), SupportLevel::L4, "{}", spec.key);
        } else {
            assert_eq!(
                detection.status,
                AgentStatus::VerificationRequired,
                "{} must stay VerificationRequired until real-host evidence exists",
                spec.key
            );
            assert!(
                adapter.support_level() < SupportLevel::L4,
                "{} must not claim L4 without real-host evidence",
                spec.key
            );
        }

        // A fresh adapter with a different home must report NOT installed.
        // App-bundle detection also checks the host's /Applications, so only
        // assert the negative for adapters that detect from config dirs.
        if spec.app_names.is_empty() {
            let other_home = fixture.home.join("elsewhere");
            fs::create_dir_all(&other_home).expect("create empty home");
            assert_eq!(
                adapter.detect(&other_home).status,
                AgentStatus::NotInstalled,
                "{} must not detect on an empty home",
                spec.key
            );
        }
    }
}

#[test]
fn gemini_cli_is_listed_scanned_and_deploys_mcp_round_trip() {
    let fixture = Fixture::with_agents(&[".gemini"]);
    write_skill(
        &fixture.home.join(".gemini/skills"),
        "gemini-demo",
        "Gemini demo skill",
        "hello gemini",
    );
    // An unrelated setting that must survive the MCP write.
    fs::write(
        fixture.home.join(".gemini/settings.json"),
        "{\n  \"theme\": \"dark\"\n}\n",
    )
    .expect("write gemini settings");

    let hub = fixture.hub();
    let gemini_id = test_agent_id(&hub, "gemini-cli");
    let view = hub
        .list_agents()
        .expect("agents")
        .into_iter()
        .find(|agent| agent.key == "gemini-cli")
        .expect("gemini-cli");
    assert_eq!(view.status, AgentStatus::VerificationRequired);
    assert_eq!(view.support_level, SupportLevel::L3);
    assert!(
        view.skill_roots.iter().any(|root| root.path
            == fixture.home.join(".gemini/skills").to_string_lossy()
            && root.exists),
        "gemini skill root missing: {:?}",
        view.skill_roots
    );
    let scan = hub.scan().expect("scan");
    let gemini_scan = scan
        .agents
        .iter()
        .find(|agent| agent.agent_key == "gemini-cli")
        .expect("gemini scan");
    assert!(
        gemini_scan.skills.iter().any(|skill| skill.slug == "gemini-demo"),
        "gemini skill not discovered: {gemini_scan:?}"
    );

    let server = hub
        .mcp_upsert(McpUpsertRequest {
            id: None,
            name: "agenthub-gemini-smoke".to_string(),
            description: Some("fixture".to_string()),
            transport: McpTransport::Stdio,
            command: Some("/usr/bin/true".to_string()),
            args: vec!["--gemini".to_string()],
            url: None,
            headers: Default::default(),
            env_keys: Vec::new(),
            credential_refs: Vec::new(),
        })
        .expect("upsert mcp");
    let plan = hub
        .mcp_plan_distribute(McpDistributeRequest {
            server_id: server.id.clone(),
            agent_ids: vec![gemini_id.clone()],
            force: false,
        })
        .expect("plan distribute");
    let result = hub
        .apply_operation(&plan.operation_id, false)
        .expect("apply mcp");
    assert_eq!(result.status, OperationStatus::Success, "{result:?}");

    let text = fs::read_to_string(fixture.home.join(".gemini/settings.json"))
        .expect("read gemini settings");
    let doc: serde_json::Value = serde_json::from_str(&text).expect("valid json");
    assert_eq!(doc["theme"], "dark", "unrelated setting preserved: {text}");
    assert_eq!(
        doc["mcpServers"]["agenthub-gemini-smoke"]["command"], "/usr/bin/true",
        "stdio server written: {text}"
    );

    let remove = hub
        .mcp_plan_remove(&server.id, vec![gemini_id])
        .expect("plan remove");
    hub.apply_operation(&remove.operation_id, false)
        .expect("apply remove");
    let doc: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(fixture.home.join(".gemini/settings.json")).expect("read"))
            .expect("valid json");
    assert!(doc["mcpServers"].get("agenthub-gemini-smoke").is_none());
    assert_eq!(doc["theme"], "dark");
}

#[test]
fn gemini_cli_http_and_sse_use_native_gemini_schema() {
    let fixture = Fixture::with_agents(&[".gemini"]);
    let hub = fixture.hub();
    let gemini_id = test_agent_id(&hub, "gemini-cli");

    for (name, transport, url) in [
        ("agenthub-gemini-http", McpTransport::Http, "https://example.invalid/http"),
        ("agenthub-gemini-sse", McpTransport::Sse, "https://example.invalid/sse"),
    ] {
        let server = hub
            .mcp_upsert(McpUpsertRequest {
                id: None,
                name: name.to_string(),
                description: None,
                transport,
                command: None,
                args: Vec::new(),
                url: Some(url.to_string()),
                headers: Default::default(),
                env_keys: Vec::new(),
                credential_refs: Vec::new(),
            })
            .expect("upsert remote mcp");
        let plan = hub
            .mcp_plan_distribute(McpDistributeRequest {
                server_id: server.id,
                agent_ids: vec![gemini_id.clone()],
                force: false,
            })
            .expect("plan distribute");
        let result = hub
            .apply_operation(&plan.operation_id, false)
            .expect("apply remote mcp");
        assert_eq!(result.status, OperationStatus::Success, "{result:?}");
    }

    let text = fs::read_to_string(fixture.home.join(".gemini/settings.json"))
        .expect("read gemini settings");
    let doc: serde_json::Value = serde_json::from_str(&text).expect("valid json");
    let http_entry = &doc["mcpServers"]["agenthub-gemini-http"];
    assert_eq!(http_entry["httpUrl"], "https://example.invalid/http", "{text}");
    assert!(http_entry.get("url").is_none(), "HTTP must not use url: {text}");
    assert!(http_entry.get("type").is_none(), "Gemini has no type field: {text}");
    let sse_entry = &doc["mcpServers"]["agenthub-gemini-sse"];
    assert_eq!(sse_entry["url"], "https://example.invalid/sse", "{text}");
    assert!(sse_entry.get("httpUrl").is_none(), "{text}");
    assert!(sse_entry.get("type").is_none(), "{text}");

    let discovered = hub
        .mcp_discover(Some(vec![gemini_id]))
        .expect("discover");
    let http_view = discovered
        .iter()
        .find(|item| item.name == "agenthub-gemini-http")
        .expect("discovered http");
    assert_eq!(http_view.transport, McpTransport::Http);
    assert_eq!(http_view.url.as_deref(), Some("https://example.invalid/http"));
    let sse_view = discovered
        .iter()
        .find(|item| item.name == "agenthub-gemini-sse")
        .expect("discovered sse");
    assert_eq!(sse_view.transport, McpTransport::Sse);
    assert_eq!(sse_view.url.as_deref(), Some("https://example.invalid/sse"));
}

#[test]
fn grok_build_deploys_mcp_to_toml_and_keeps_existing_config() {
    let fixture = Fixture::with_agents(&[".grok"]);
    fs::write(
        fixture.home.join(".grok/config.toml"),
        "model = \"grok-4\"\n",
    )
    .expect("write grok config");
    let hub = fixture.hub();
    let id = test_agent_id(&hub, "grok-build");
    let server = hub
        .mcp_upsert(McpUpsertRequest {
            id: None,
            name: "agenthub-grok-smoke".to_string(),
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
    let plan = hub
        .mcp_plan_distribute(McpDistributeRequest {
            server_id: server.id.clone(),
            agent_ids: vec![id.clone()],
            force: false,
        })
        .expect("plan distribute");
    let result = hub
        .apply_operation(&plan.operation_id, false)
        .expect("apply mcp");
    assert_eq!(result.status, OperationStatus::Success, "{result:?}");

    let text = fs::read_to_string(fixture.home.join(".grok/config.toml")).expect("read config");
    let doc = text.parse::<toml_edit::DocumentMut>().expect("valid toml");
    assert_eq!(doc["model"].as_str(), Some("grok-4"));
    assert_eq!(
        doc["mcp_servers"]["agenthub-grok-smoke"]["command"].as_str(),
        Some("/usr/bin/true")
    );

    let remove = hub
        .mcp_plan_remove(&server.id, vec![id])
        .expect("plan remove");
    hub.apply_operation(&remove.operation_id, false)
        .expect("apply remove");
    let text = fs::read_to_string(fixture.home.join(".grok/config.toml")).expect("read config");
    assert!(text.contains("model = \"grok-4\""));
    assert!(!text.contains("agenthub-grok-smoke"));
}

#[test]
fn codebuddy_mcp_target_uses_first_existing_candidate() {
    // No config file yet: the default .mcp.json path is offered.
    let fresh = Fixture::with_agents(&[".codebuddy"]);
    let hub = fresh.hub();
    let target = hub
        .list_agents()
        .expect("agents")
        .into_iter()
        .find(|agent| agent.key == "codebuddy")
        .expect("codebuddy")
        .mcp_targets
        .into_iter()
        .next()
        .expect("codebuddy mcp target");
    assert_eq!(
        target.path,
        fresh.home.join(".codebuddy/.mcp.json").to_string_lossy()
    );

    // Legacy mcp.json exists: CodeBuddy reads that file first, so AgentHub
    // must target it too instead of shadowing it with .mcp.json.
    let legacy = Fixture::with_agents(&[".codebuddy"]);
    fs::write(legacy.home.join(".codebuddy/mcp.json"), "{}\n").expect("write legacy file");
    let hub = legacy.hub();
    let target = hub
        .list_agents()
        .expect("agents")
        .into_iter()
        .find(|agent| agent.key == "codebuddy")
        .expect("codebuddy")
        .mcp_targets
        .into_iter()
        .next()
        .expect("codebuddy mcp target");
    assert_eq!(
        target.path,
        legacy.home.join(".codebuddy/mcp.json").to_string_lossy()
    );
}

#[test]
fn copilot_cli_remote_and_stdio_use_native_schema() {
    let fixture = Fixture::with_agents(&[".copilot"]);
    let hub = fixture.hub();
    let id = test_agent_id(&hub, "copilot-cli");

    let http = hub
        .mcp_upsert(McpUpsertRequest {
            id: None,
            name: "agenthub-copilot-http".to_string(),
            description: None,
            transport: McpTransport::Http,
            command: None,
            args: Vec::new(),
            url: Some("https://example.invalid/mcp".to_string()),
            headers: Default::default(),
            env_keys: Vec::new(),
            credential_refs: Vec::new(),
        })
        .expect("upsert http mcp");
    let plan = hub
        .mcp_plan_distribute(McpDistributeRequest {
            server_id: http.id,
            agent_ids: vec![id.clone()],
            force: false,
        })
        .expect("plan distribute http");
    let result = hub
        .apply_operation(&plan.operation_id, false)
        .expect("apply http");
    assert_eq!(result.status, OperationStatus::Success, "{result:?}");

    let stdio = hub
        .mcp_upsert(McpUpsertRequest {
            id: None,
            name: "agenthub-copilot-stdio".to_string(),
            description: None,
            transport: McpTransport::Stdio,
            command: Some("/usr/bin/true".to_string()),
            args: vec!["--copilot".to_string()],
            url: None,
            headers: Default::default(),
            env_keys: Vec::new(),
            credential_refs: Vec::new(),
        })
        .expect("upsert stdio mcp");
    let plan = hub
        .mcp_plan_distribute(McpDistributeRequest {
            server_id: stdio.id,
            agent_ids: vec![id.clone()],
            force: false,
        })
        .expect("plan distribute stdio");
    let result = hub
        .apply_operation(&plan.operation_id, false)
        .expect("apply stdio");
    assert_eq!(result.status, OperationStatus::Success, "{result:?}");

    let text = fs::read_to_string(fixture.home.join(".copilot/mcp-config.json"))
        .expect("read copilot mcp config");
    let doc: serde_json::Value = serde_json::from_str(&text).expect("valid json");
    assert_eq!(doc["mcpServers"]["agenthub-copilot-http"]["url"], "https://example.invalid/mcp");
    assert_eq!(doc["mcpServers"]["agenthub-copilot-http"]["type"], "http");
    assert_eq!(doc["mcpServers"]["agenthub-copilot-stdio"]["type"], "local", "{text}");
    assert_eq!(doc["mcpServers"]["agenthub-copilot-stdio"]["command"], "/usr/bin/true");
    assert_eq!(doc["mcpServers"]["agenthub-copilot-stdio"]["args"][0], "--copilot");

    let discovered = hub.mcp_discover(Some(vec![id])).expect("discover");
    let stdio_view = discovered
        .iter()
        .find(|item| item.name == "agenthub-copilot-stdio")
        .expect("discovered stdio");
    assert_eq!(stdio_view.transport, McpTransport::Stdio);
    assert_eq!(stdio_view.command.as_deref(), Some("/usr/bin/true"));
    assert_eq!(stdio_view.args, vec!["--copilot".to_string()]);
    let http_view = discovered
        .iter()
        .find(|item| item.name == "agenthub-copilot-http")
        .expect("discovered http");
    assert_eq!(http_view.transport, McpTransport::Http);
    assert_eq!(http_view.url.as_deref(), Some("https://example.invalid/mcp"));
}

#[test]
fn opencode_typed_schema_and_jsonc_round_trip() {
    // Fresh install: no config file yet → default opencode.json (not .jsonc).
    let fresh = Fixture::with_agents(&[".config/opencode"]);
    let hub = fresh.hub();
    let fresh_target = hub
        .list_agents()
        .expect("agents")
        .into_iter()
        .find(|agent| agent.key == "opencode")
        .expect("opencode")
        .mcp_targets
        .into_iter()
        .next()
        .expect("opencode mcp target");
    assert_eq!(
        fresh_target.path,
        fresh.home.join(".config/opencode/opencode.json").to_string_lossy()
    );

    let fixture = Fixture::with_agents(&[".config/opencode"]);
    let config_path = fixture.home.join(".config/opencode/opencode.jsonc");
    // JSONC with comments, a trailing comma and an unrelated existing MCP entry.
    fs::write(
        &config_path,
        r#"{
  // OpenCode accepts comments in .jsonc — URLs inside strings must survive
  "theme": "dark",
  "mcp": {
    "existing": {
      "type": "local",
      "command": ["echo", "hi"],
    },
    "existing-remote": { "type": "remote", "url": "https://existing.invalid/mcp" },
  },
}
"#,
    )
    .expect("write opencode jsonc");

    let hub = fixture.hub();
    let id = test_agent_id(&hub, "opencode");
    let view = hub
        .list_agents()
        .expect("agents")
        .into_iter()
        .find(|agent| agent.key == "opencode")
        .expect("opencode");
    assert_eq!(
        view.mcp_targets[0].path,
        config_path.to_string_lossy(),
        "opencode.jsonc wins over opencode.json when both exist"
    );

    let stdio = hub
        .mcp_upsert(McpUpsertRequest {
            id: None,
            name: "agenthub-opencode-stdio".to_string(),
            description: None,
            transport: McpTransport::Stdio,
            command: Some("/usr/bin/true".to_string()),
            args: vec!["--oc".to_string()],
            url: None,
            headers: Default::default(),
            env_keys: Vec::new(),
            credential_refs: Vec::new(),
        })
        .expect("upsert stdio mcp");
    let plan = hub
        .mcp_plan_distribute(McpDistributeRequest {
            server_id: stdio.id,
            agent_ids: vec![id.clone()],
            force: false,
        })
        .expect("plan distribute stdio");
    let result = hub
        .apply_operation(&plan.operation_id, false)
        .expect("apply stdio");
    assert_eq!(result.status, OperationStatus::Success, "{result:?}");

    let remote = hub
        .mcp_upsert(McpUpsertRequest {
            id: None,
            name: "agenthub-opencode-remote".to_string(),
            description: None,
            transport: McpTransport::Http,
            command: None,
            args: Vec::new(),
            url: Some("https://example.invalid/opencode".to_string()),
            headers: Default::default(),
            env_keys: Vec::new(),
            credential_refs: Vec::new(),
        })
        .expect("upsert remote mcp");
    let plan = hub
        .mcp_plan_distribute(McpDistributeRequest {
            server_id: remote.id,
            agent_ids: vec![id.clone()],
            force: false,
        })
        .expect("plan distribute remote");
    let result = hub
        .apply_operation(&plan.operation_id, false)
        .expect("apply remote");
    assert_eq!(result.status, OperationStatus::Success, "{result:?}");

    let text = fs::read_to_string(&config_path).expect("read opencode config");
    let doc: serde_json::Value = serde_json::from_str(&text).expect("valid json after rewrite");
    assert_eq!(doc["theme"], "dark", "unrelated root key preserved: {text}");
    assert_eq!(doc["mcp"]["existing"]["command"][0], "echo", "existing entry preserved");
    assert_eq!(
        doc["mcp"]["existing-remote"]["url"], "https://existing.invalid/mcp",
        "URLs in strings must survive JSONC comment stripping: {text}"
    );
    let local = &doc["mcp"]["agenthub-opencode-stdio"];
    assert_eq!(local["type"], "local");
    assert_eq!(local["command"][0], "/usr/bin/true");
    assert_eq!(local["command"][1], "--oc");
    assert!(local.get("args").is_none(), "OpenCode puts args in the command array");
    let remote_entry = &doc["mcp"]["agenthub-opencode-remote"];
    assert_eq!(remote_entry["type"], "remote");
    assert_eq!(remote_entry["url"], "https://example.invalid/opencode");

    let discovered = hub.mcp_discover(Some(vec![id])).expect("discover");
    let local_view = discovered
        .iter()
        .find(|item| item.name == "agenthub-opencode-stdio")
        .expect("discovered local");
    assert_eq!(local_view.format, "json:mcp@opencode");
    assert_eq!(local_view.transport, McpTransport::Stdio);
    assert_eq!(local_view.command.as_deref(), Some("/usr/bin/true"));
    assert_eq!(local_view.args, vec!["--oc".to_string()]);
    let remote_view = discovered
        .iter()
        .find(|item| item.name == "agenthub-opencode-remote")
        .expect("discovered remote");
    assert_eq!(remote_view.transport, McpTransport::Http);
    assert_eq!(remote_view.url.as_deref(), Some("https://example.invalid/opencode"));
}

#[test]
fn windsurf_and_qwen_code_use_their_native_remote_schema() {
    // Windsurf: remote entries use serverUrl.
    let fixture = Fixture::with_agents(&[".codeium/windsurf"]);
    let hub = fixture.hub();
    let id = test_agent_id(&hub, "windsurf");
    let server = hub
        .mcp_upsert(McpUpsertRequest {
            id: None,
            name: "agenthub-windsurf-remote".to_string(),
            description: None,
            transport: McpTransport::Http,
            command: None,
            args: Vec::new(),
            url: Some("https://example.invalid/windsurf".to_string()),
            headers: Default::default(),
            env_keys: Vec::new(),
            credential_refs: Vec::new(),
        })
        .expect("upsert mcp");
    let plan = hub
        .mcp_plan_distribute(McpDistributeRequest {
            server_id: server.id,
            agent_ids: vec![id],
            force: false,
        })
        .expect("plan");
    let result = hub
        .apply_operation(&plan.operation_id, false)
        .expect("apply");
    assert_eq!(result.status, OperationStatus::Success, "{result:?}");
    let text = fs::read_to_string(fixture.home.join(".codeium/windsurf/mcp_config.json"))
        .expect("read windsurf mcp config");
    let doc: serde_json::Value = serde_json::from_str(&text).expect("valid json");
    assert_eq!(doc["mcpServers"]["agenthub-windsurf-remote"]["serverUrl"], "https://example.invalid/windsurf");
    assert!(doc["mcpServers"]["agenthub-windsurf-remote"].get("url").is_none());

    // Qwen Code shares Gemini's settings schema (httpUrl / url, no type).
    let fixture = Fixture::with_agents(&[".qwen"]);
    let hub = fixture.hub();
    let id = test_agent_id(&hub, "qwen-code");
    let server = hub
        .mcp_upsert(McpUpsertRequest {
            id: None,
            name: "agenthub-qwen-http".to_string(),
            description: None,
            transport: McpTransport::Http,
            command: None,
            args: Vec::new(),
            url: Some("https://example.invalid/qwen".to_string()),
            headers: Default::default(),
            env_keys: Vec::new(),
            credential_refs: Vec::new(),
        })
        .expect("upsert mcp");
    let plan = hub
        .mcp_plan_distribute(McpDistributeRequest {
            server_id: server.id,
            agent_ids: vec![id],
            force: false,
        })
        .expect("plan");
    let result = hub
        .apply_operation(&plan.operation_id, false)
        .expect("apply");
    assert_eq!(result.status, OperationStatus::Success, "{result:?}");
    let text = fs::read_to_string(fixture.home.join(".qwen/settings.json")).expect("read qwen settings");
    let doc: serde_json::Value = serde_json::from_str(&text).expect("valid json");
    assert_eq!(doc["mcpServers"]["agenthub-qwen-http"]["httpUrl"], "https://example.invalid/qwen");
    assert!(doc["mcpServers"]["agenthub-qwen-http"].get("type").is_none());
}

#[test]
fn upgraded_claude_code_and_cursor_adapters_are_complete() {
    // Claude Code
    let fixture = Fixture::with_agents(&[".claude"]);
    fs::write(fixture.home.join(".claude.json"), "{}\n").expect("write claude json");
    let hub = fixture.hub();
    let claude = hub
        .list_agents()
        .expect("agents")
        .into_iter()
        .find(|agent| agent.key == "claude-code")
        .expect("claude-code");
    assert_eq!(claude.status, AgentStatus::Installed);
    assert_eq!(claude.support_level, SupportLevel::L3);
    assert!(
        claude
            .mcp_targets
            .iter()
            .any(|target| target.path == fixture.home.join(".claude.json").to_string_lossy()
                && target.format == "json:mcpServers")
    );

    // Cursor
    let fixture = Fixture::with_agents(&[".cursor"]);
    let hub = fixture.hub();
    let cursor = hub
        .list_agents()
        .expect("agents")
        .into_iter()
        .find(|agent| agent.key == "cursor")
        .expect("cursor");
    assert_eq!(cursor.status, AgentStatus::Installed);
    assert_eq!(cursor.support_level, SupportLevel::L3);
    assert!(
        cursor
            .mcp_targets
            .iter()
            .any(|target| target.path == fixture.home.join(".cursor/mcp.json").to_string_lossy())
    );
    assert!(
        cursor
            .skill_roots
            .iter()
            .any(|root| root.path == fixture.home.join(".agents/skills").to_string_lossy()),
        "Cursor also scans the shared ~/.agents/skills root"
    );
}

#[test]
fn shared_agents_adapter_targets_the_standard_directory() {
    let fixture = Fixture::with_agents(&[".agents"]);
    write_skill(
        &fixture.home.join(".agents/skills"),
        "shared-demo",
        "Shared demo skill",
        "hello shared",
    );
    let hub = fixture.hub();
    let shared = hub
        .list_agents()
        .expect("agents")
        .into_iter()
        .find(|agent| agent.key == "agents-shared")
        .expect("agents-shared");
    assert_ne!(shared.status, AgentStatus::NotInstalled);
    assert_eq!(shared.support_level, SupportLevel::L2);
    assert_eq!(
        shared.mcp_targets.len(),
        0,
        "the shared adapter only covers skills; MCP schemas differ per agent"
    );
    assert!(
        shared
            .skill_roots
            .iter()
            .any(|root| root.path == fixture.home.join(".agents/skills").to_string_lossy())
    );
}

#[test]
fn support_level_serializes_in_lowercase() {
    let value = serde_json::to_value(SupportLevel::L3).expect("serialize");
    assert_eq!(value, serde_json::json!("l3"));
    assert_eq!(SupportLevel::L4.as_str(), "l4");
    assert!(SupportLevel::L4 > SupportLevel::L2);
}
