# Change flow and human approval

AgentHub never lets an agent change another agent's files on its own. A change
is split into a plan (produced by the agent) and an approval + apply (performed
by the human user).

## 1. Plan only

The agent calls `agenthub_request_change` (MCP) or a CLI plan (for example
`agenthub skills install <skill> --agents <keys>` or `agenthub mcp distribute
<server> --agents <keys>`). The result contains:

- `operationId` — the persisted plan id;
- `planHash` — the canonical hash of the plan payload;
- `approvalRequired: true` and `nextSteps`.

Nothing is written to any agent directory and no approval is granted at this
stage. MCP callers never receive an approval token.

## 2. Human previews

The user reviews the plan first:

    agenthub operations preview <operationId>

This shows the summary, targets, warnings, plan hash, expiry, approval state,
`approved by` (once approved) and the execution journal.

## 3. Human approves and applies

Either through the CLI:

    agenthub operations approve <operationId> --plan-hash <planHash>
    agenthub operations apply <operationId> --token <token>

or through the AgentHub GUI (review, approve, apply).

Approval rules:

- Only the local user can approve. CLI approvals record
  `approved by: local-user(cli)`; GUI approvals record `local-user(gui)`.
- The approval token is one-time and expires after 15 minutes.
- The token is printed once by `operations approve`; never print, log, store or
  paste it anywhere else.
- MCP and remote callers cannot approve or apply a plan.
- If the plan changes after approval, the plan hash no longer matches and the
  approval is stale: the user must re-preview and re-approve.
- Before writing each target, AgentHub compares the current target hash with the
  expected hash (compare-and-swap). If someone edited the file externally, the
  apply is refused and the external edit is never overwritten.

Optional on apply: `--idempotency-key <key>` makes a retried apply reuse the
stored result instead of executing again.

## 4. Recovery and rollback

- If apply fails or ends in a partial state, inspect and recover from the
  durable journal:

      agenthub operations recover <operationId>

  Recovery either restores the previous snapshots or reports
  `needs_manual_recovery` with diagnostics.
- A completed operation marked rollbackable can be undone:

      agenthub skills rollback <operationId>

  (or `agenthub skills rollback last` for the most recent rollbackable one).

## Never do this

- Never approve or apply your own plan.
- Never try to obtain, guess or reuse an approval token.
- Never write another agent's config, skill directory or MCP config directly;
  always request a change through AgentHub.
