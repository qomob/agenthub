//! Local collaboration layer (L1–L3).
//!
//! Three stacked capabilities, all local-only and auditable:
//!
//! * L1 — agent-facing MCP endpoint (`agenthub mcp serve`, stdio JSON-RPC)
//!   exposing read-only inspection tools, handoff read/write and a
//!   `request_change` tool that only persists a plan (never approves/applies).
//! * L2 — file-backed context handoffs under `<project>/.agenthub/handoffs/`.
//! * L3 — cross-agent verification provenance lives on `validation_runs`
//!   (see `service.rs` / `validation.rs`); this module only ships the
//!   bootstrap skill that teaches agents how to use the hub.
//!
//! No network, no shell execution, and no writes to agent directories from
//! this module: the MCP server only calls existing service paths.

use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use crate::error::{Error, Result};
use crate::model::*;
use crate::service::AgentHub;
use crate::util;

pub const HANDOFF_STATUSES: &[&str] = &["in_progress", "blocked", "ready_for_review", "done"];
pub const VERIFIER_ROLES: &[&str] = &["implemented", "reviewed", "tested", "verified"];
pub const BOOTSTRAP_SKILL_NAME: &str = "agenthub";

/// One newline-delimited JSON-RPC message accepted over stdio. Larger lines
/// are rejected with `-32600` instead of being buffered without bound.
pub const MAX_MCP_MESSAGE_BYTES: usize = 1024 * 1024;
/// Handoff content limits (defense against runaway or misbehaving agents).
pub const MAX_GOAL_CHARS: usize = 4096;
pub const MAX_AGENT_CHARS: usize = 128;
pub const MAX_TOPIC_CHARS: usize = 128;
pub const MAX_LIST_ITEMS: usize = 200;
pub const MAX_ITEM_CHARS: usize = 2048;
pub const MAX_HANDOFF_BYTES: usize = 256 * 1024;
pub const MAX_SIMILAR_HANDOFFS: usize = 5;
const MAX_PARENT_CHAIN: usize = 512;
/// Protocol versions this minimal tool endpoint implements. An unsupported
/// client request is negotiated down to the server-supported baseline.
pub const SUPPORTED_PROTOCOL_VERSIONS: &[&str] = &["2025-06-18"];
pub const DEFAULT_PROTOCOL_VERSION: &str = "2025-06-18";
/// Retry policy for cross-process runtime-lock contention inside the MCP
/// tool loop (core `runtime::acquire` itself never waits).
const BLOCKED_RETRY_ATTEMPTS: usize = 25;
const BLOCKED_RETRY_DELAY_MS: u64 = 40;

/// Skill installed into agents so they know the collaboration hub exists.
/// Canonical source: `skills/agenthub/SKILL.md` (embedded at build time).
pub const BOOTSTRAP_SKILL_MD: &str = include_str!("../../../skills/agenthub/SKILL.md");
/// Progressive-disclosure CLI reference materialized under `references/cli.md`.
pub const BOOTSTRAP_CLI_REFERENCE_MD: &str =
    include_str!("../../../skills/agenthub/references/cli.md");
/// Progressive-disclosure approval-flow reference materialized under
/// `references/change-flow.md`.
pub const BOOTSTRAP_CHANGE_FLOW_REFERENCE_MD: &str =
    include_str!("../../../skills/agenthub/references/change-flow.md");

// ---------------------------------------------------------------------------
// Handoff storage
// ---------------------------------------------------------------------------

pub fn validate_handoff_id(id: &str) -> Result<()> {
    if id.is_empty() || id.len() > 96 {
        return Err(Error::msg("handoff id must be 1-96 characters"));
    }
    if !id
        .chars()
        .all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_')
    {
        return Err(Error::msg(
            "handoff id may contain only letters, digits, '-' and '_'",
        ));
    }
    Ok(())
}

pub fn handoff_dir(project: &Path) -> PathBuf {
    project.join(".agenthub").join("handoffs")
}

/// Verify one path component of the handoff directory chain.
///
/// Returns `Ok(true)` when it exists as a real directory, `Ok(false)` when it
/// does not exist yet, and `Err(Blocked)` when it is a symlink or a non-dir.
fn check_handoff_dir_component(path: &Path) -> Result<bool> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) => {
            if meta.file_type().is_symlink() {
                return Err(Error::blocked(format!(
                    "refusing handoff access through symlink: {}",
                    path.display()
                )));
            }
            if !meta.is_dir() {
                return Err(Error::blocked(format!(
                    "handoff path is not a directory: {}",
                    path.display()
                )));
            }
            Ok(true)
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(err) => Err(err.into()),
    }
}

/// Resolve `<project>/.agenthub/handoffs`, refusing symlinked components and
/// verifying the resolved directory stays inside the canonical project root.
/// When `create` is false and the directory does not exist, returns `Ok(None)`.
fn handoff_dir_checked(project: &Path, create: bool) -> Result<Option<PathBuf>> {
    let base = project.join(".agenthub");
    if !check_handoff_dir_component(&base)? {
        if !create {
            return Ok(None);
        }
        std::fs::create_dir_all(&base)?;
        check_handoff_dir_component(&base)?;
    }
    let dir = base.join("handoffs");
    if !check_handoff_dir_component(&dir)? {
        if !create {
            return Ok(None);
        }
        std::fs::create_dir_all(&dir)?;
        check_handoff_dir_component(&dir)?;
    }
    let canonical_project = std::fs::canonicalize(project)?;
    let canonical_dir = std::fs::canonicalize(&dir)?;
    if !canonical_dir.starts_with(&canonical_project) {
        return Err(Error::blocked(format!(
            "handoff directory escapes project root: {}",
            dir.display()
        )));
    }
    Ok(Some(canonical_dir))
}

/// Refuse to read or overwrite a symlinked handoff file inside an otherwise
/// valid project directory.
fn reject_symlinked_handoff_file(path: &Path) -> Result<()> {
    if std::fs::symlink_metadata(path)
        .map(|meta| meta.file_type().is_symlink())
        .unwrap_or(false)
    {
        return Err(Error::blocked(format!(
            "refusing handoff access through symlinked file: {}",
            path.display()
        )));
    }
    Ok(())
}

pub fn handoff_to_summary(handoff: &Handoff) -> HandoffSummary {
    HandoffSummary {
        id: handoff.id.clone(),
        goal: handoff.goal.clone(),
        status: handoff.status.clone(),
        from_agent: handoff.from_agent.clone(),
        to_agent: handoff.to_agent.clone(),
        topic: handoff.topic.clone(),
        parent_id: handoff.parent_id.clone(),
        updated_at: handoff.updated_at.clone(),
    }
}

pub fn render_handoff_markdown(handoff: &Handoff) -> String {
    let mut out = String::new();
    out.push_str(&format!("# Agent Handoff: {}\n\n", handoff.id));
    out.push_str(&format!("- **Goal**: {}\n", handoff.goal));
    out.push_str(&format!("- **Status**: {}\n", handoff.status));
    out.push_str(&format!("- **From**: {}", handoff.from_agent));
    if let Some(version) = &handoff.from_agent_version {
        out.push_str(&format!(" (v{version})"));
    }
    out.push('\n');
    out.push_str(&format!(
        "- **To**: {}\n",
        handoff.to_agent.clone().unwrap_or_else(|| "(any agent)".to_string())
    ));
    if let Some(topic) = &handoff.topic {
        out.push_str(&format!("- **Topic**: {topic}\n"));
    }
    if let Some(parent_id) = &handoff.parent_id {
        out.push_str(&format!("- **Parent**: {parent_id}\n"));
    }
    out.push_str(&format!("- **Created**: {}\n", handoff.created_at));
    out.push_str(&format!("- **Updated**: {}\n\n", handoff.updated_at));

    let sections: [(&str, &[String]); 6] = [
        ("Done", &handoff.done),
        ("Changed files", &handoff.changed_files),
        ("Decisions", &handoff.decisions),
        ("Open questions", &handoff.open_questions),
        ("Next steps", &handoff.next_steps),
        ("Verification", &handoff.verification),
    ];
    for (title, items) in sections {
        out.push_str(&format!("## {title}\n\n"));
        if items.is_empty() {
            out.push_str("- (none)\n\n");
        } else {
            for item in items {
                out.push_str(&format!("- {item}\n"));
            }
            out.push('\n');
        }
    }
    out
}

fn validate_text_field(label: &str, value: &str, max_chars: usize) -> Result<()> {
    if value.chars().count() > max_chars {
        return Err(Error::msg(format!(
            "handoff {label} exceeds {max_chars} characters"
        )));
    }
    Ok(())
}

fn validate_list_field(label: &str, items: &[String]) -> Result<()> {
    if items.len() > MAX_LIST_ITEMS {
        return Err(Error::msg(format!(
            "handoff {label} has too many items (max {MAX_LIST_ITEMS})"
        )));
    }
    for item in items {
        validate_text_field(label, item, MAX_ITEM_CHARS)?;
    }
    Ok(())
}

pub fn build_handoff(request: HandoffWriteRequest, existing: Option<Handoff>) -> Result<Handoff> {
    let goal = request.goal.trim().to_string();
    if goal.is_empty() {
        return Err(Error::msg("handoff goal is required"));
    }
    validate_text_field("goal", &goal, MAX_GOAL_CHARS)?;
    let from_agent = request.from_agent.trim().to_string();
    if from_agent.is_empty() {
        return Err(Error::msg("handoff from_agent is required"));
    }
    validate_text_field("from_agent", &from_agent, MAX_AGENT_CHARS)?;
    let to_agent = request.to_agent.map(|agent| agent.trim().to_string()).filter(|agent| !agent.is_empty());
    if let Some(to_agent) = &to_agent {
        validate_text_field("to_agent", to_agent, MAX_AGENT_CHARS)?;
    }
    let topic = request
        .topic
        .map(|topic| topic.trim().to_string())
        .filter(|topic| !topic.is_empty());
    if let Some(topic) = &topic {
        validate_text_field("topic", topic, MAX_TOPIC_CHARS)?;
    }
    let parent_id = request
        .parent_id
        .map(|parent| parent.trim().to_string())
        .filter(|parent| !parent.is_empty());
    if let Some(parent_id) = &parent_id {
        validate_handoff_id(parent_id)?;
    }
    validate_list_field("done", &request.done)?;
    validate_list_field("changed_files", &request.changed_files)?;
    validate_list_field("decisions", &request.decisions)?;
    validate_list_field("open_questions", &request.open_questions)?;
    validate_list_field("next_steps", &request.next_steps)?;
    validate_list_field("verification", &request.verification)?;
    let status = request
        .status
        .clone()
        .filter(|status| !status.trim().is_empty())
        .or_else(|| existing.as_ref().map(|handoff| handoff.status.clone()))
        .unwrap_or_else(|| "in_progress".to_string());
    if !HANDOFF_STATUSES.contains(&status.as_str()) {
        return Err(Error::msg(format!(
            "handoff status must be one of {}",
            HANDOFF_STATUSES.join(", ")
        )));
    }
    let requested_id = request.id.clone();
    let now = util::now();
    let handoff = match existing {
        Some(existing) => Handoff {
            id: existing.id,
            goal,
            status,
            from_agent,
            to_agent: to_agent.or(existing.to_agent),
            from_agent_version: existing.from_agent_version,
            topic: topic.or(existing.topic),
            parent_id: parent_id.or(existing.parent_id),
            done: request.done,
            changed_files: request.changed_files,
            decisions: request.decisions,
            open_questions: request.open_questions,
            next_steps: request.next_steps,
            verification: request.verification,
            created_at: existing.created_at,
            updated_at: now,
        },
        None => {
            let id = match requested_id {
                Some(id) => {
                    validate_handoff_id(&id)?;
                    id
                }
                None => format!("ho-{}", util::new_id()),
            };
            Handoff {
                id,
                goal,
                status,
                from_agent,
                to_agent,
                from_agent_version: None,
                topic,
                parent_id,
                done: request.done,
                changed_files: request.changed_files,
                decisions: request.decisions,
                open_questions: request.open_questions,
                next_steps: request.next_steps,
                verification: request.verification,
                created_at: now.clone(),
                updated_at: now,
            }
        }
    };
    let size = serde_json::to_vec(&handoff)?.len();
    if size > MAX_HANDOFF_BYTES {
        return Err(Error::msg(format!(
            "handoff is too large ({size} bytes, max {MAX_HANDOFF_BYTES} bytes)"
        )));
    }
    Ok(handoff)
}

pub fn read_handoff_file(project: &Path, id: &str) -> Result<Handoff> {
    validate_handoff_id(id)?;
    let Some(dir) = handoff_dir_checked(project, false)? else {
        return Err(Error::not_found(format!("handoff '{id}' does not exist")));
    };
    let path = dir.join(format!("{id}.json"));
    reject_symlinked_handoff_file(&path)?;
    let text = std::fs::read_to_string(&path)
        .map_err(|_| Error::not_found(format!("handoff '{id}' does not exist")))?;
    serde_json::from_str(&text)
        .map_err(|err| Error::msg(format!("handoff '{id}' is unreadable: {err}")))
}

pub fn read_all_handoffs(project: &Path) -> Result<Vec<Handoff>> {
    let Some(dir) = handoff_dir_checked(project, false)? else {
        return Ok(Vec::new());
    };
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return Ok(Vec::new());
    };
    let mut out = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|ext| ext.to_str()) != Some("json") {
            continue;
        }
        if entry
            .file_type()
            .map(|kind| kind.is_symlink())
            .unwrap_or(true)
        {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        let Ok(handoff) = serde_json::from_str::<Handoff>(&text) else {
            continue;
        };
        out.push(handoff);
    }
    out.sort_by(|a, b| {
        b.updated_at
            .cmp(&a.updated_at)
            .then_with(|| a.id.cmp(&b.id))
    });
    Ok(out)
}

pub fn list_handoff_files(project: &Path) -> Result<Vec<HandoffSummary>> {
    Ok(read_all_handoffs(project)?
        .iter()
        .map(handoff_to_summary)
        .collect())
}

/// Validate the parent link of a handoff (existence, self-reference and cycles)
/// and inherit the parent's topic when the handoff has none of its own.
pub fn resolve_handoff_links(project: &Path, handoff: &mut Handoff) -> Result<()> {
    let Some(parent_id) = handoff.parent_id.clone() else {
        return Ok(());
    };
    if parent_id == handoff.id {
        return Err(Error::msg("handoff cannot use itself as parent_id"));
    }
    let parent = read_handoff_file(project, &parent_id).map_err(|err| match err {
        Error::NotFound(_) => Error::not_found(format!(
            "handoff parent '{parent_id}' does not exist in this project"
        )),
        other => other,
    })?;
    if handoff.topic.is_none() {
        handoff.topic = parent.topic.clone();
    }
    let mut seen = vec![parent.id.clone()];
    let mut cursor = parent.parent_id.clone();
    while let Some(ancestor_id) = cursor {
        if ancestor_id == handoff.id {
            return Err(Error::msg(format!(
                "handoff parent_id '{parent_id}' would create a cycle"
            )));
        }
        if seen.contains(&ancestor_id) {
            return Err(Error::msg(format!(
                "handoff parent chain of '{parent_id}' already contains a cycle"
            )));
        }
        if seen.len() >= MAX_PARENT_CHAIN {
            return Err(Error::msg(format!(
                "handoff parent chain exceeds {MAX_PARENT_CHAIN} links"
            )));
        }
        seen.push(ancestor_id.clone());
        let ancestor = read_handoff_file(project, &ancestor_id)?;
        cursor = ancestor.parent_id;
    }
    let size = serde_json::to_vec(&*handoff)?.len();
    if size > MAX_HANDOFF_BYTES {
        return Err(Error::msg(format!(
            "handoff is too large ({size} bytes, max {MAX_HANDOFF_BYTES} bytes)"
        )));
    }
    Ok(())
}

fn trimmed_nonempty(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
}

/// Apply status/agent/topic/query/limit filters to handoff summaries
/// (newest first, as returned by [`list_handoff_files`]).
pub fn filter_handoffs(
    handoffs: Vec<HandoffSummary>,
    filter: &HandoffListFilter,
) -> Result<Vec<HandoffSummary>> {
    let status = trimmed_nonempty(filter.status.as_deref()).map(|value| value.to_lowercase());
    if let Some(status) = &status {
        if !HANDOFF_STATUSES.contains(&status.as_str()) {
            return Err(Error::msg(format!(
                "handoff status filter must be one of {}",
                HANDOFF_STATUSES.join(", ")
            )));
        }
    }
    if let Some(limit) = filter.limit {
        if limit == 0 {
            return Err(Error::msg("handoff limit must be at least 1"));
        }
    }
    let from_agent =
        trimmed_nonempty(filter.from_agent.as_deref()).map(|value| value.to_lowercase());
    let to_agent = trimmed_nonempty(filter.to_agent.as_deref()).map(|value| value.to_lowercase());
    let topic = trimmed_nonempty(filter.topic.as_deref()).map(|value| value.to_lowercase());
    let query = trimmed_nonempty(filter.query.as_deref()).map(|value| value.to_lowercase());

    let mut out = Vec::new();
    for handoff in handoffs {
        if let Some(status) = &status {
            if handoff.status.to_lowercase() != *status {
                continue;
            }
        }
        if let Some(from_agent) = &from_agent {
            if handoff.from_agent.to_lowercase() != *from_agent {
                continue;
            }
        }
        if let Some(to_agent) = &to_agent {
            if handoff
                .to_agent
                .as_deref()
                .map(str::to_lowercase)
                .as_deref()
                != Some(to_agent.as_str())
            {
                continue;
            }
        }
        if let Some(topic) = &topic {
            if handoff
                .topic
                .as_deref()
                .map(str::to_lowercase)
                .as_deref()
                != Some(topic.as_str())
            {
                continue;
            }
        }
        if let Some(query) = &query {
            let haystack = format!(
                "{} {} {} {} {}",
                handoff.id,
                handoff.goal,
                handoff.topic.as_deref().unwrap_or_default(),
                handoff.from_agent,
                handoff.to_agent.as_deref().unwrap_or_default()
            )
            .to_lowercase();
            if !haystack.contains(query) {
                continue;
            }
        }
        out.push(handoff);
        if let Some(limit) = filter.limit {
            if out.len() >= limit {
                break;
            }
        }
    }
    Ok(out)
}

fn normalize_goal(value: &str) -> String {
    value
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

/// Lightweight duplicate/continuation hint: new handoffs should extend an
/// existing one instead of creating a duplicate. Matches exact/substring goals
/// (for non-trivial goals) and active handoffs that share the topic.
pub fn find_similar_handoffs(
    project: &Path,
    goal: &str,
    topic: Option<&str>,
    exclude_id: Option<&str>,
) -> Result<Vec<HandoffSummary>> {
    let goal_norm = normalize_goal(goal);
    let goal_chars = goal_norm.chars().count();
    let topic_norm = topic
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_lowercase);
    let mut out = Vec::new();
    for handoff in read_all_handoffs(project)? {
        if exclude_id == Some(handoff.id.as_str()) {
            continue;
        }
        let other_goal = normalize_goal(&handoff.goal);
        let other_chars = other_goal.chars().count();
        let same_goal = !goal_norm.is_empty() && goal_norm == other_goal;
        let substring_goal = goal_chars >= 6
            && other_chars >= 6
            && (goal_norm.contains(&other_goal) || other_goal.contains(&goal_norm));
        let same_topic_active = handoff.status != "done"
            && topic_norm.is_some()
            && handoff
                .topic
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_lowercase)
                == topic_norm;
        if same_goal || substring_goal || same_topic_active {
            out.push(handoff_to_summary(&handoff));
            if out.len() >= MAX_SIMILAR_HANDOFFS {
                break;
            }
        }
    }
    Ok(out)
}

pub fn write_handoff_files(project: &Path, handoff: &Handoff) -> Result<()> {
    validate_handoff_id(&handoff.id)?;
    let dir = handoff_dir_checked(project, true)?
        .ok_or_else(|| Error::msg("handoff directory could not be created"))?;
    let json_path = dir.join(format!("{}.json", handoff.id));
    let md_path = dir.join(format!("{}.md", handoff.id));
    reject_symlinked_handoff_file(&json_path)?;
    reject_symlinked_handoff_file(&md_path)?;
    let json_text = serde_json::to_string_pretty(handoff)?;
    let markdown = render_handoff_markdown(handoff);
    let previous_json = std::fs::read(&json_path).ok();
    let outcome = (|| -> Result<()> {
        util::atomic_write(&json_path, json_text.as_bytes())?;
        util::atomic_write(&md_path, markdown.as_bytes())?;
        Ok(())
    })();
    if let Err(err) = outcome {
        // Non-crash failure: restore the previous JSON so the JSON/MD pair is
        // not left half-updated. A hard crash between the two renames can still
        // leave a stale MD, but JSON is canonical and MD is a derived view.
        match previous_json {
            Some(bytes) => {
                let _ = util::atomic_write(&json_path, &bytes);
            }
            None => {
                let _ = std::fs::remove_file(&json_path);
            }
        }
        return Err(err);
    }
    Ok(())
}

/// Require the project to be inside one of the user-registered project roots.
pub fn authorize_project(hub: &AgentHub, project: &Path) -> Result<PathBuf> {
    let canonical = std::fs::canonicalize(project).map_err(|_| {
        Error::not_found(format!(
            "project directory does not exist: {}",
            project.display()
        ))
    })?;
    if !canonical.is_dir() {
        return Err(Error::not_found(format!(
            "project path is not a directory: {}",
            project.display()
        )));
    }
    for root in hub.project_roots()? {
        if let Ok(root) = std::fs::canonicalize(&root) {
            if canonical == root || canonical.starts_with(&root) {
                return Ok(canonical);
            }
        }
    }
    Err(Error::blocked(format!(
        "project is not registered as a project root: {} (register it in AgentHub Settings or `agenthub projects add <path>`)",
        project.display()
    )))
}

/// Materialize the embedded bootstrap skill in the data dir and import it into
/// the central library (idempotent across runs).
pub fn ensure_bootstrap_skill(hub: &AgentHub) -> Result<Skill> {
    let dir = hub
        .config_ref()
        .data_dir
        .join("collab")
        .join("bootstrap")
        .join(BOOTSTRAP_SKILL_NAME);
    std::fs::create_dir_all(&dir)?;
    let files: [(&str, &str); 3] = [
        ("SKILL.md", BOOTSTRAP_SKILL_MD),
        ("references/cli.md", BOOTSTRAP_CLI_REFERENCE_MD),
        (
            "references/change-flow.md",
            BOOTSTRAP_CHANGE_FLOW_REFERENCE_MD,
        ),
    ];
    for (relative, content) in files {
        let path = dir.join(relative);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let existing = std::fs::read_to_string(&path).unwrap_or_default();
        if existing != content {
            util::atomic_write(&path, content.as_bytes())?;
        }
    }
    let imported = hub.import_skill(ImportRequest {
        source: ImportSource::Folder {
            path: dir.to_string_lossy().to_string(),
        },
        skill_path: None,
        version_label: None,
        notes: Some("AgentHub local collaboration bootstrap skill".to_string()),
    })?;
    Ok(imported.skill)
}

// ---------------------------------------------------------------------------
// L1 — local stdio MCP endpoint
// ---------------------------------------------------------------------------

/// Serialize tool arguments: agents may use snake_case or camelCase.
fn arg<'a>(args: &'a Value, names: &[&str]) -> Option<&'a Value> {
    names.iter().find_map(|name| args.get(*name))
}

fn arg_string(args: &Value, names: &[&str]) -> Option<String> {
    arg(args, names)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
}

fn arg_strings(args: &Value, names: &[&str]) -> Vec<String> {
    match arg(args, names) {
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_string)
            .collect(),
        Some(Value::String(value)) if !value.trim().is_empty() => vec![value.clone()],
        _ => Vec::new(),
    }
}

fn arg_bool(args: &Value, names: &[&str]) -> bool {
    arg(args, names).and_then(Value::as_bool).unwrap_or(false)
}

fn arg_limit(args: &Value) -> Result<Option<usize>> {
    match arg(args, &["limit"]) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => value
            .as_u64()
            .map(|value| value as usize)
            .or_else(|| {
                value
                    .as_str()
                    .and_then(|text| text.trim().parse::<usize>().ok())
            })
            .map(Some)
            .ok_or_else(|| Error::msg("limit must be a non-negative integer")),
    }
}

pub fn tool_definitions() -> Value {
    json!([
        {
            "name": "agenthub_agents",
            "description": "List agents known to AgentHub with detection status, support level and skill counts. Read-only.",
            "inputSchema": { "type": "object", "properties": {}, "additionalProperties": false }
        },
        {
            "name": "agenthub_capabilities",
            "description": "List skills in the central library with their installations. Optional filters: agent_key (only skills installed on that agent), query (name/slug/description substring). Read-only.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "agent_key": { "type": "string" },
                    "query": { "type": "string" }
                }
            }
        },
        {
            "name": "agenthub_health",
            "description": "Return the health verdict for one capability (capability_id or slug) or the full health overview when omitted. Read-only.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "capability_id": { "type": "string", "description": "Skill id or slug" }
                }
            }
        },
        {
            "name": "agenthub_handoff_write",
            "description": "Create (no id) or update (with id) a handoff note under <project>/.agenthub/handoffs/. Task lines are linked with topic and parent_id (topic is inherited from the parent when omitted; parent must exist and cycles are rejected). The project must be a registered project root. Returns the stored handoff plus similarHandoffs (updates/continuations to consider instead of creating duplicates).",
            "inputSchema": {
                "type": "object",
                "required": ["goal", "from_agent"],
                "properties": {
                    "project": { "type": "string", "description": "Project directory (optional when the server was started with --project)" },
                    "id": { "type": "string" },
                    "goal": { "type": "string" },
                    "status": { "type": "string", "enum": HANDOFF_STATUSES },
                    "from_agent": { "type": "string" },
                    "to_agent": { "type": "string" },
                    "topic": { "type": "string", "description": "Task-line label shared by related handoffs; inherited from parent_id when omitted." },
                    "parent_id": { "type": "string", "description": "Previous handoff id in the same task line (must exist in the project)." },
                    "done": { "type": "array", "items": { "type": "string" } },
                    "changed_files": { "type": "array", "items": { "type": "string" } },
                    "decisions": { "type": "array", "items": { "type": "string" } },
                    "open_questions": { "type": "array", "items": { "type": "string" } },
                    "next_steps": { "type": "array", "items": { "type": "string" } },
                    "verification": { "type": "array", "items": { "type": "string" } }
                }
            }
        },
        {
            "name": "agenthub_handoff_read",
            "description": "Read a handoff by id, or list handoff summaries when id is omitted. Listing accepts optional filters: status, from_agent, to_agent, topic, query (substring over id/goal/topic/agents) and limit. The project must be a registered project root. Read-only.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "project": { "type": "string" },
                    "id": { "type": "string" },
                    "status": { "type": "string", "enum": HANDOFF_STATUSES },
                    "from_agent": { "type": "string" },
                    "to_agent": { "type": "string" },
                    "topic": { "type": "string" },
                    "query": { "type": "string" },
                    "limit": { "type": "integer", "minimum": 1 }
                }
            }
        },
        {
            "name": "agenthub_request_change",
            "description": "Plan a change for human approval. kind=install_skill (skill/capability_id + agents) or kind=distribute_mcp (server_id or name + agents). Only persists a plan; never approves or applies it. Returns operationId and planHash.",
            "inputSchema": {
                "type": "object",
                "required": ["kind", "agents"],
                "properties": {
                    "kind": { "type": "string", "enum": ["install_skill", "distribute_mcp"] },
                    "agents": { "type": "array", "items": { "type": "string" }, "description": "Agent keys or ids" },
                    "skill": { "type": "string", "description": "Skill id or slug (install_skill)" },
                    "capability_id": { "type": "string" },
                    "server_id": { "type": "string", "description": "MCP server id or name (distribute_mcp)" },
                    "strategy": { "type": "string", "enum": ["copy", "symlink"] },
                    "force": { "type": "boolean" }
                }
            }
        }
    ])
}

fn resolve_project(
    default_project: Option<&Path>,
    args: &Value,
) -> Result<PathBuf> {
    if let Some(project) = arg_string(args, &["project", "project_path", "projectPath", "cwd"]) {
        return Ok(PathBuf::from(project));
    }
    if let Some(project) = default_project {
        return Ok(project.to_path_buf());
    }
    Err(Error::msg(
        "project is required: pass a registered project path or start the server with `agenthub mcp serve --project <dir>`",
    ))
}

fn resolve_agent_ids(hub: &AgentHub, args: &Value) -> Result<Vec<String>> {
    let requested = arg_strings(args, &["agents", "agent_keys", "agentKeys", "agent_ids", "agentIds"]);
    if requested.is_empty() {
        return Err(Error::msg("agents is required (agent keys or ids)"));
    }
    let agents = hub.list_agents()?;
    let mut ids = Vec::new();
    for wanted in requested {
        let Some(agent) = agents
            .iter()
            .find(|agent| agent.key == wanted || agent.id == wanted)
        else {
            return Err(Error::msg(format!("unknown agent '{wanted}'")));
        };
        if !ids.contains(&agent.id) {
            ids.push(agent.id.clone());
        }
    }
    Ok(ids)
}

fn resolve_skill_id(hub: &AgentHub, args: &Value) -> Result<String> {
    let wanted = arg_string(
        args,
        &["skill", "skill_id", "skillId", "capability_id", "capabilityId"],
    )
    .ok_or_else(|| Error::msg("skill (id or slug) is required"))?;
    let skills = hub.list_skills()?;
    skills
        .iter()
        .find(|skill| {
            skill.id == wanted
                || skill.slug.eq_ignore_ascii_case(&wanted)
                || skill.name.eq_ignore_ascii_case(&wanted)
        })
        .map(|skill| skill.id.clone())
        .ok_or_else(|| Error::not_found(format!("skill '{wanted}' does not exist")))
}

fn change_plan_payload(plan: &OperationPlan) -> Value {
    json!({
        "operationId": plan.operation_id,
        "planHash": plan.plan_hash,
        "approvalState": plan.approval_state,
        "approvalRequired": true,
        "expiresAt": plan.expires_at,
        "summary": plan.summary,
        "warnings": plan.warnings,
        "items": plan.items.iter().map(|item| json!({
            "agentKey": item.agent_key,
            "agentName": item.agent_name,
            "action": serde_json::to_value(item.action).unwrap_or(Value::Null),
            "targetPath": item.target_path,
            "warnings": item.warnings,
        })).collect::<Vec<_>>(),
        "nextSteps": [
            format!("agenthub operations preview {}", plan.operation_id),
            format!("agenthub operations approve {} --plan-hash {}", plan.operation_id, plan.plan_hash),
            format!("agenthub operations apply {} --token <token>", plan.operation_id),
            "Or review and approve it in the AgentHub GUI.".to_string(),
        ],
        "note": "Planned only. Nothing was written and no approval was granted; a human must approve and apply this plan."
    })
}

fn dispatch_tool(
    hub: &AgentHub,
    default_project: Option<&Path>,
    tool: &str,
    args: &Value,
) -> Result<Value> {
    match tool {
        "agenthub_agents" => {
            let agents = hub.list_agents()?;
            Ok(json!({
                "agents": agents.into_iter().map(|agent| json!({
                    "id": agent.id,
                    "key": agent.key,
                    "name": agent.name,
                    "vendor": agent.vendor,
                    "status": serde_json::to_value(agent.status).unwrap_or(Value::Null),
                    "supportLevel": agent.support_level.as_str(),
                    "skillCount": agent.skill_count,
                    "installedSkillCount": agent.installed_skill_count,
                    "skillRoots": agent.skill_roots.iter().map(|root| json!({
                        "path": root.path, "exists": root.exists, "writable": root.writable, "scope": root.scope,
                    })).collect::<Vec<_>>(),
                    "mcpTargets": agent.mcp_targets.iter().map(|target| json!({
                        "path": target.path, "format": target.format, "exists": target.exists, "writable": target.writable,
                    })).collect::<Vec<_>>(),
                    "notes": agent.notes,
                })).collect::<Vec<_>>()
            }))
        }
        "agenthub_capabilities" => {
            let query = arg_string(args, &["query", "q"]).map(|value| value.to_lowercase());
            let agent_filter = arg_string(args, &["agent_key", "agentKey", "agent"]);
            let mut skills = Vec::new();
            for skill in hub.list_skills()? {
                if let Some(query) = &query {
                    let haystack = format!(
                        "{} {} {}",
                        skill.slug, skill.name, skill.description
                    )
                    .to_lowercase();
                    if !haystack.contains(query) {
                        continue;
                    }
                }
                if let Some(agent_key) = &agent_filter {
                    let installed = skill
                        .installations
                        .iter()
                        .any(|installation| installation.agent_key == *agent_key);
                    if !installed {
                        continue;
                    }
                }
                skills.push(json!({
                    "id": skill.id,
                    "slug": skill.slug,
                    "name": skill.name,
                    "description": skill.description,
                    "version": skill.version,
                    "updateAvailable": skill.update_available,
                    "installations": skill.installations.iter().map(|installation| json!({
                        "agentKey": installation.agent_key,
                        "agentName": installation.agent_name,
                        "state": serde_json::to_value(installation.state).unwrap_or(Value::Null),
                        "targetPath": installation.target_path,
                    })).collect::<Vec<_>>(),
                }));
            }
            Ok(json!({ "count": skills.len(), "skills": skills }))
        }
        "agenthub_health" => {
            if let Some(wanted) = arg_string(args, &["capability_id", "capabilityId", "skill", "slug"]) {
                let skills = hub.list_skills()?;
                let capability = skills
                    .iter()
                    .find(|skill| skill.id == wanted || skill.slug.eq_ignore_ascii_case(&wanted))
                    .ok_or_else(|| Error::not_found(format!("skill '{wanted}' does not exist")))?;
                Ok(serde_json::to_value(hub.skill_health(&capability.id)?)?)
            } else {
                Ok(serde_json::to_value(hub.health_overview()?)?)
            }
        }
        "agenthub_handoff_write" => {
            let project = resolve_project(default_project, args)?;
            let request = HandoffWriteRequest {
                id: arg_string(args, &["id"]),
                goal: arg_string(args, &["goal"])
                    .ok_or_else(|| Error::msg("goal is required"))?,
                status: arg_string(args, &["status"]),
                from_agent: arg_string(args, &["from_agent", "fromAgent", "from"])
                    .ok_or_else(|| Error::msg("from_agent is required"))?,
                to_agent: arg_string(args, &["to_agent", "toAgent", "to"]),
                topic: arg_string(args, &["topic"]),
                parent_id: arg_string(args, &["parent_id", "parentId", "parent"]),
                done: arg_strings(args, &["done"]),
                changed_files: arg_strings(args, &["changed_files", "changedFiles"]),
                decisions: arg_strings(args, &["decisions"]),
                open_questions: arg_strings(args, &["open_questions", "openQuestions"]),
                next_steps: arg_strings(args, &["next_steps", "nextSteps"]),
                verification: arg_strings(args, &["verification"]),
            };
            let handoff = hub.handoff_write(&project.to_string_lossy(), request)?;
            let similar = hub.handoff_similar(
                &project.to_string_lossy(),
                &handoff.goal,
                handoff.topic.as_deref(),
                Some(&handoff.id),
            )?;
            let mut payload = serde_json::to_value(&handoff)?;
            if let Some(object) = payload.as_object_mut() {
                object.insert(
                    "similarHandoffs".to_string(),
                    serde_json::to_value(&similar)?,
                );
            }
            Ok(payload)
        }
        "agenthub_handoff_read" => {
            let project = resolve_project(default_project, args)?;
            if let Some(id) = arg_string(args, &["id", "handoff_id", "handoffId"]) {
                Ok(serde_json::to_value(hub.handoff_read(
                    &project.to_string_lossy(),
                    &id,
                )?)?)
            } else {
                let filter = HandoffListFilter {
                    status: arg_string(args, &["status"]),
                    from_agent: arg_string(args, &["from_agent", "fromAgent", "from"]),
                    to_agent: arg_string(args, &["to_agent", "toAgent", "to"]),
                    topic: arg_string(args, &["topic"]),
                    query: arg_string(args, &["query", "q"]),
                    limit: arg_limit(args)?,
                };
                let handoffs = hub.handoff_list_filtered(&project.to_string_lossy(), &filter)?;
                Ok(json!({ "count": handoffs.len(), "handoffs": serde_json::to_value(&handoffs)? }))
            }
        }
        "agenthub_request_change" => {
            let kind = arg_string(args, &["kind", "action"]).unwrap_or_default();
            let agent_ids = resolve_agent_ids(hub, args)?;
            let force = arg_bool(args, &["force"]);
            let plan = match kind.as_str() {
                "install_skill" | "install" => {
                    let capability_id = resolve_skill_id(hub, args)?;
                    let strategy = arg_string(args, &["strategy"]).map(|value| {
                        InstallStrategy::parse(&value)
                    });
                    hub.plan_install(InstallRequest {
                        capability_id,
                        version_id: None,
                        agent_ids,
                        strategy,
                        force,
                    })?
                }
                "distribute_mcp" | "mcp_distribute" => {
                    let wanted = arg_string(args, &["server_id", "serverId", "server", "name"])
                        .ok_or_else(|| Error::msg("server_id or name is required for distribute_mcp"))?;
                    let servers = hub.mcp_servers()?;
                    let server = servers
                        .iter()
                        .find(|server| server.id == wanted || server.name == wanted)
                        .ok_or_else(|| Error::not_found(format!("MCP server '{wanted}' does not exist")))?;
                    hub.mcp_plan_distribute(McpDistributeRequest {
                        server_id: server.id.clone(),
                        agent_ids,
                        force,
                    })?
                }
                other => {
                    return Err(Error::msg(format!(
                        "unknown change kind '{other}' (expected install_skill or distribute_mcp)"
                    )))
                }
            };
            Ok(change_plan_payload(&plan))
        }
        other => Err(Error::unsupported(format!("unknown tool '{other}'"))),
    }
}

fn ok_response(id: Value, result: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "result": result })
}

fn error_response(id: Value, code: i64, message: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}

fn call_tool(hub: &AgentHub, default_project: Option<&Path>, id: Value, params: &Value) -> Value {
    let tool = params
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let args = params
        .get("arguments")
        .cloned()
        .unwrap_or_else(|| json!({}));
    let mut outcome = dispatch_tool(hub, default_project, &tool, &args);
    let mut attempts = 1;
    while matches!(&outcome, Err(Error::Blocked(_))) && attempts < BLOCKED_RETRY_ATTEMPTS {
        std::thread::sleep(std::time::Duration::from_millis(BLOCKED_RETRY_DELAY_MS));
        outcome = dispatch_tool(hub, default_project, &tool, &args);
        attempts += 1;
    }
    let (text, is_error) = match &outcome {
        Ok(value) => (
            serde_json::to_string_pretty(value).unwrap_or_else(|_| "null".to_string()),
            false,
        ),
        Err(err) => (format!("error: {err}"), true),
    };
    // Every tool call is audited. Auditing is best-effort under the runtime
    // lock (it retries briefly): a long-held lock by another mutating process
    // must not fail an otherwise successful read tool.
    let _ = hub.collab_audit_tool(&tool, !is_error);
    ok_response(
        id,
        json!({
            "content": [{ "type": "text", "text": text }],
            "isError": is_error,
        }),
    )
}

fn handle_message(hub: &AgentHub, default_project: Option<&Path>, line: &str) -> Option<Value> {
    let request: Value = match serde_json::from_str(line) {
        Ok(value) => value,
        Err(err) => {
            return Some(error_response(
                Value::Null,
                -32700,
                &format!("parse error: {err}"),
            ))
        }
    };
    let Some(id) = request.get("id").cloned() else {
        // JSON-RPC notification (e.g. notifications/initialized): no response.
        return None;
    };
    let method = request
        .get("method")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let params = request.get("params").cloned().unwrap_or_else(|| json!({}));
    match method {
        "initialize" => {
            let requested = params
                .get("protocolVersion")
                .and_then(Value::as_str)
                .unwrap_or(DEFAULT_PROTOCOL_VERSION);
            let negotiated = if SUPPORTED_PROTOCOL_VERSIONS.contains(&requested) {
                requested
            } else {
                DEFAULT_PROTOCOL_VERSION
            };
            Some(ok_response(
                id,
                json!({
                    "protocolVersion": negotiated,
                    "capabilities": { "tools": {} },
                    "serverInfo": { "name": "agenthub", "version": env!("CARGO_PKG_VERSION") }
                }),
            ))
        }
        "ping" => Some(ok_response(id, json!({}))),
        "tools/list" => Some(ok_response(id, json!({ "tools": tool_definitions() }))),
        "tools/call" => Some(call_tool(hub, default_project, id, &params)),
        other => Some(error_response(
            id,
            -32601,
            &format!("method not found: {other}"),
        )),
    }
}

/// Serve the MCP stdio endpoint on the process's stdin/stdout.
pub fn serve_stdio(hub: &AgentHub, project: Option<PathBuf>) -> Result<()> {
    let stdin = std::io::stdin();
    let stdout = std::io::stdout();
    let reader = stdin.lock();
    let mut writer = stdout.lock();
    serve_io(hub, project, reader, &mut writer)
}

enum BoundedLine {
    Eof,
    TooLarge,
    Line(Vec<u8>),
}

/// Read one newline-terminated message without buffering more than `max_bytes`.
/// Oversized lines are consumed through their newline so the next message can
/// still be processed.
fn read_bounded_line<R: BufRead>(reader: &mut R, max_bytes: usize) -> Result<BoundedLine> {
    let mut line: Vec<u8> = Vec::new();
    loop {
        let (take, has_newline, too_large) = {
            let available = reader.fill_buf()?;
            if available.is_empty() {
                return if line.is_empty() {
                    Ok(BoundedLine::Eof)
                } else {
                    Ok(BoundedLine::Line(line))
                };
            }
            let newline_pos = available.iter().position(|byte| *byte == b'\n');
            let take = newline_pos.map(|pos| pos + 1).unwrap_or(available.len());
            let too_large = line.len() + take > max_bytes;
            if !too_large {
                line.extend_from_slice(&available[..take]);
            }
            (take, newline_pos.is_some(), too_large)
        };
        reader.consume(take);
        if too_large {
            if !has_newline {
                loop {
                    let (consume, ended) = {
                        let available = reader.fill_buf()?;
                        if available.is_empty() {
                            break;
                        }
                        let pos = available.iter().position(|byte| *byte == b'\n');
                        let consume = pos.map(|index| index + 1).unwrap_or(available.len());
                        (consume, pos.is_some())
                    };
                    reader.consume(consume);
                    if ended {
                        break;
                    }
                }
            }
            return Ok(BoundedLine::TooLarge);
        }
        if has_newline {
            return Ok(BoundedLine::Line(line));
        }
    }
}

fn write_response<W: Write>(writer: &mut W, response: &Value) -> Result<()> {
    serde_json::to_writer(&mut *writer, response)?;
    writer.write_all(b"\n")?;
    writer.flush()?;
    Ok(())
}

/// Testable MCP loop: newline-delimited JSON-RPC over any reader/writer.
pub fn serve_io<R: BufRead, W: Write>(
    hub: &AgentHub,
    project: Option<PathBuf>,
    mut reader: R,
    writer: &mut W,
) -> Result<()> {
    loop {
        match read_bounded_line(&mut reader, MAX_MCP_MESSAGE_BYTES)? {
            BoundedLine::Eof => break,
            BoundedLine::TooLarge => {
                let response = error_response(
                    Value::Null,
                    -32600,
                    &format!("request exceeds the {MAX_MCP_MESSAGE_BYTES} byte limit"),
                );
                write_response(writer, &response)?;
            }
            BoundedLine::Line(bytes) => {
                let text = String::from_utf8_lossy(&bytes);
                let trimmed = text.trim();
                if trimmed.is_empty() {
                    continue;
                }
                if let Some(response) = handle_message(hub, project.as_deref(), trimmed) {
                    write_response(writer, &response)?;
                }
            }
        }
    }
    Ok(())
}
