---
name: agenthub
description: Use AgentHub's local collaboration hub to inspect agents, skills, MCP servers and health, write or read agent handoff notes (including task-line topic/parent links), and request skill/MCP changes that a human must approve.
version: 1.1.0
---

# AgentHub collaboration hub

Use this skill when:

- you work alongside other AI agents (Codex, DSH, ZCode, Claude Code, etc.) and need to hand off work;
- you need to know which agents, skills, MCP servers or health states exist on this Mac;
- you need a skill installed or an MCP server distributed to another agent.

AgentHub is local-first. It is the shared source of truth for local agent
capabilities, and every change to an agent's files goes through a human-approved
plan.

## Rules (do not break these)

- **Never edit another agent's config or skill directory directly.** Ask for the change through `agenthub_request_change` (or a CLI plan); a human must approve it in AgentHub.
- **Never approve or apply your own change.** Only the user can approve a plan; approval tokens stay with the user — never ask for, accept or use one.
- Keep handoffs factual: record only what you actually did, decided, changed, and still need.
- Continue a task line instead of restarting: pass `topic` (a short label) and `parent_id` (the previous handoff id). Omit `topic` on a child to inherit it from the parent.
- Before creating a new handoff, check `similarHandoffs` in the write result (and `agenthub_handoff_read` filters): if an existing handoff already covers the goal, update it by `id` instead.
- Handoff files are local project files (`<project>/.agenthub/handoffs/`); never put secrets, tokens or credentials in them.

## MCP tools (server `agenthub mcp serve`)

If the user has registered this MCP server, prefer these tools:

- `agenthub_agents` — list supported agents, detection status, support level and counts.
- `agenthub_capabilities` — list skills in the central library (filter by `agent_key` or `query`).
- `agenthub_health` — health verdict for one capability or the overview.
- `agenthub_handoff_write` — create or update a handoff (`goal`, `from_agent`, optional `to_agent`, `topic`, `parent_id`, `done`, `changed_files`, `decisions`, `open_questions`, `next_steps`, `verification`). Requires a registered project (`project` argument when the server was not started with `--project`). Returns `similarHandoffs`.
- `agenthub_handoff_read` — read a handoff by `id`, or list summaries when `id` is omitted (optional filters: `status`, `from_agent`, `to_agent`, `topic`, `query`, `limit`).
- `agenthub_request_change` — plan (never apply) `install_skill` or `distribute_mcp`; the result contains `operationId` and `planHash` and requires human approval.

Register this endpoint for your agent key (run as the user, or ask the user to):

    agenthub collab register-mcp --agents <your-agent-key> --yes

## CLI fallback (when MCP tools are not available)

- `agenthub agents list --json`
- `agenthub skills list --json`, `agenthub health --json`
- `agenthub handoff list --project <dir> [--topic <t>] [--status <s>] [--query <q>]`
- `agenthub handoff show <id> --project <dir>`
- `agenthub handoff new --project <dir> --from <agent> --to <agent> --goal "<goal>" [--topic <t>] [--parent-id <id>] ...`
- `agenthub projects add <dir>`, `agenthub projects list`
- `agenthub collab bootstrap --agents <keys> --yes` (installs this skill)

A change request is planned only; a human approves and applies it:

    agenthub operations preview <operationId>
    agenthub operations approve <operationId> --plan-hash <planHash>
    agenthub operations apply <operationId> --token <token>

## References

- `references/cli.md` — command quick reference, exit codes and approval roles.
- `references/change-flow.md` — the human-approval chain, stale plans, recovery and rollback.
