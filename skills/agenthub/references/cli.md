# agenthub CLI quick reference

Global flags: `--json` (machine-readable output; the v3.1 commands use the
`{ok, data, requestId}` envelope) and `--home <DIR>` (alternate AgentHub home,
maps `AGENTHUB_HOME`).

## Inspection and projects

- `agenthub doctor` — check library, database, data dir, git and agents.
- `agenthub diagnostics [FILE]` — export a secret-free JSON diagnostics report.
- `agenthub agents list` — list agents with detection status and roots.
- `agenthub agents inspect <agent-key>` — adapter support state and evidence.
- `agenthub health [--agents] [--record]` — capability health overview; `--agents`
  shows agent versions and health, `--record` records detected versions.
- `agenthub projects list | add <path> | remove <path>` — registered project roots
  (required for handoffs and project-scope scans).

## Skills

- `agenthub skills list` — skills stored in the central library.
- `agenthub skills scan` — read-only scan of every agent skill root.
- `agenthub skills import (--path <PATH> | --git <URL>) [--ref <REF>] [--skill-path <REL>] [--version-label <LABEL>] [--notes <TEXT>]`
- `agenthub skills install <skill-id> --agents <keys> [--strategy copy|symlink] [--dry-run] [--yes] [--force]`
- `agenthub skills uninstall <installation-id>... [--dry-run] [--yes] [--force]`
- `agenthub skills sync [--dry-run] [--yes] [--force]`
- `agenthub skills rollback <operation-id|last>`
- `agenthub skills audit <skill> [--version <version-id>]`
- `agenthub skills deps <skill> [--version <version-id>]`
- `agenthub skills impact <skill> [--from <version-id>] [--to <version-id>]`
- `agenthub skills validate <skill> --case <name> --status <passed|failed|needs_attention|unverified> [--agent <key>] [--verifier-agent <key>] [--role implemented|reviewed|tested|verified] [--kind manual|static|environment|regression] [--notes <text>] [--evidence <uri>] [--version <version-id>]`
- `agenthub skills adopt [--agents <keys>] [--include-read-only] [--max <n>] [--dry-run] [--yes]`

## Operations (plan → approve → apply)

- `agenthub operations list [--limit <n>]`
- `agenthub operations preview <id>` — plan hash, expiry, approval state and journal.
- `agenthub operations approve <id> --plan-hash <hash>` — prints the one-time approval token.
- `agenthub operations apply <id> --token <token> [--idempotency-key <key>]`
- `agenthub operations recover <id>` — recover a failed/partial operation from its durable journal.

Approval roles: CLI approvals record `approved by: local-user(cli)`; GUI approvals
record `local-user(gui)`. MCP/remote callers cannot approve or apply. Never print,
log or persist approval tokens beyond the one-time output of `operations approve`.

## MCP

- `agenthub mcp list`
- `agenthub mcp discover [--agent <key>]`
- `agenthub mcp distribute <server-id> --agents <keys> [--dry-run] [--yes] [--force]`
- `agenthub mcp serve [--project <dir>]` — stdio JSON-RPC endpoint for agents.

## Collab and handoff

- `agenthub collab bootstrap --agents <keys> [--dry-run] [--yes] [--force]` — import
  the built-in `agenthub` skill and deploy it to the target agents.
- `agenthub collab register-mcp --agents <keys> [--name agenthub] [--dry-run] [--yes] [--force]`
  — define this CLI as an MCP server and distribute it to agents.
- `agenthub handoff list [--project <dir>] [--status <s>] [--from <agent>] [--to <agent>] [--topic <t>] [--query <text>] [--limit <n>]`
- `agenthub handoff show <id> [--project <dir>]`
- `agenthub handoff new [--project <dir>] [--id <id>] --goal <goal> --from <agent> [--to <agent>] [--topic <t>] [--parent-id <id>] [--status <s>] [--done <item>]... [--changed-file <path>]... [--decision <text>]... [--open-question <text>]... [--next-step <text>]... [--verification <text>]...`

## Backup, profiles, stack and cost (briefly)

- `agenthub backup create` / `agenthub backup restore <id>` / `agenthub backups list`
- `agenthub profiles list`
- `agenthub stack list | show <id> | add --name <name> [--vendor <v>] [--overlap-group <g>] [--notes <n>] | edit <id> [...] | confirm <id> | merge <child-id> --into <id> --yes | delete <id> --yes`
- `agenthub sub add --stack <id> --product <name> --billing-type <free|subscription|usage|hybrid|unknown> [...] | edit <id> [...] | delete <id> --yes`
- `agenthub cost report | simulate [--cancel <id>] [--reduce <id>:<minor>] [--replace <id>:<minor>:<CCY>:<period>] [--deactivate <id>] | settings | set [--threshold <CCY:minor>] [--window <days|default>]`

## Exit codes

- `0` — success.
- `1` — legacy failure (older commands / unclassified errors).
- `2` — partial result, or plan-only / dry-run / blocked plan (needs `--yes` or `--force`).
- `3` — invalid input or unsupported capability/operation.
- `4` — approval failure, stale plan or conflict (re-preview and re-approve).
- `5` — runtime failure, external modification, rollback blocked, or `needs_manual_recovery`.
