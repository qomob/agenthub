#!/usr/bin/env bash
# Isolated end-to-end verification of the L1–L3 collaboration layer.
#
# Runs against a temporary AGENTHUB_HOME and a temporary project; the real
# ~/.agenthub and real agent directories are never read or written. The only
# host touch is read-only /Applications detection done by `agents list`.
#
# Usage: scripts/collab_verify.sh
# Exit: 0 when every check passes, non-zero on the first failure.

set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
BIN="$ROOT/target/debug/agenthub"
if [ ! -x "$BIN" ]; then
  (cd "$ROOT" && ./scripts/cargo.sh build -p agenthub-cli >/dev/null)
fi

WORK="$(mktemp -d "${TMPDIR:-/tmp}/agenthub-collab-verify-XXXXXX")"
trap 'rm -rf "$WORK"' EXIT

HOME_DIR="$WORK/home"
PROJECT="$WORK/project"
mkdir -p "$HOME_DIR/.codex/skills" "$HOME_DIR/.dsh" "$HOME_DIR/.zcode/skills" "$PROJECT"
export AGENTHUB_HOME="$HOME_DIR"
unset AGENTHUB_DATA_DIR

pass() { printf 'PASS  %s\n' "$1"; }
fail() { printf 'FAIL  %s\n' "$1" >&2; exit 1; }
expect_exit() { # expect_exit <expected> <label> <cmd...>
  local expected="$1" label="$2"; shift 2
  set +e
  "$@"
  local code=$?
  set -e
  if [ "$code" -ne "$expected" ]; then
    fail "$label (expected exit $expected, got $code)"
  fi
}

echo "workdir: $WORK"
echo "binary:  $BIN"

# 1. Catalog: 40 adapters, support levels present.
"$BIN" agents list --json > "$WORK/agents.json"
python3 - "$WORK/agents.json" <<'PY'
import json, sys
agents = json.load(open(sys.argv[1]))
assert len(agents) == 40, f"expected 40 adapters, got {len(agents)}"
codex = next(a for a in agents if a["key"] == "codex")
assert codex["supportLevel"] == "l4", codex
print("PASS  catalog: 40 adapters, codex supportLevel=l4")
PY

# 2. Register the project root.
"$BIN" projects add "$PROJECT" --json > "$WORK/projects.json"
python3 - "$WORK/projects.json" <<'PY'
import json, sys
roots = json.load(open(sys.argv[1]))
assert len(roots) == 1, roots
print("PASS  projects add: registered")
PY

# 3. Bootstrap skill: plan-only must not write; --yes deploys through plan/apply.
expect_exit 2 "collab bootstrap plan-only" "$BIN" collab bootstrap --agents codex,zcode --json > "$WORK/bootstrap-plan.json"
python3 - "$WORK/bootstrap-plan.json" <<'PY'
import json, sys
payload = json.load(open(sys.argv[1]))
assert payload["applied"] is False, payload
assert payload["plan"]["summary"]["blocked"] == 0, payload
print("PASS  collab bootstrap plan-only: no write, exit 2")
PY
[ ! -e "$HOME_DIR/.codex/skills/agenthub/SKILL.md" ] || fail "plan-only wrote the bootstrap skill"
"$BIN" collab bootstrap --agents codex,zcode --yes --json > "$WORK/bootstrap-apply.json"
python3 - "$WORK/bootstrap-apply.json" "$HOME_DIR" <<'PY'
import json, os, sys
payload = json.load(open(sys.argv[1]))
home = sys.argv[2]
assert payload["applied"] is True, payload
assert payload["result"]["status"] == "success", payload
assert payload["skill"]["slug"] == "agenthub", payload
for key, rel in (("codex", ".codex/skills"), ("zcode", ".zcode/skills")):
    path = os.path.join(home, rel, "agenthub", "SKILL.md")
    assert os.path.isfile(path), f"missing deployed skill for {key}: {path}"
    text = open(path).read()
    assert "agenthub_request_change" in text
print("PASS  collab bootstrap --yes: deployed to codex and zcode")
PY

# 4. Handoff generation: JSON + Markdown, list, show.
"$BIN" handoff new --project "$PROJECT" --goal "验证跨 Agent 交接生成能力" \
  --from codex --to zcode --status in_progress --topic avatar-gen \
  --done "协作底座已实现" --changed-file "crates/agenthub-core/src/collab.rs" \
  --decision "handoff 同时写 JSON 与 Markdown" --open-question "是否自动从会话日志提取？" \
  --next-step "由 ZCode 复核" --verification "cargo test 通过" --json > "$WORK/handoff.json"
HANDOFF_ID="$(python3 - "$WORK/handoff.json" <<'PY'
import json, sys
handoff = json.load(open(sys.argv[1]))
assert handoff["status"] == "in_progress"
assert handoff["fromAgent"] == "codex" and handoff["toAgent"] == "zcode"
assert handoff["topic"] == "avatar-gen", handoff
assert handoff["done"] == ["协作底座已实现"]
assert handoff["nextSteps"] == ["由 ZCode 复核"]
print(handoff["id"])
PY
)"
[ -f "$PROJECT/.agenthub/handoffs/$HANDOFF_ID.json" ] || fail "handoff json missing"
[ -f "$PROJECT/.agenthub/handoffs/$HANDOFF_ID.md" ] || fail "handoff markdown missing"
grep -q "## Next steps" "$PROJECT/.agenthub/handoffs/$HANDOFF_ID.md" || fail "handoff markdown sections missing"
"$BIN" handoff list --project "$PROJECT" --json > "$WORK/handoffs.json"
python3 - "$WORK/handoffs.json" "$HANDOFF_ID" <<'PY'
import json, sys
handoffs = json.load(open(sys.argv[1]))
assert len(handoffs) == 1 and handoffs[0]["id"] == sys.argv[2], handoffs
print("PASS  handoff new/list: JSON + Markdown generated")
PY
"$BIN" handoff show "$HANDOFF_ID" --project "$PROJECT" | grep -q "验证跨 Agent 交接生成能力" \
  || fail "handoff show output missing goal"
pass "handoff show: markdown rendered"

# 4a. Task-line links (topic/parent_id), list filters and similar-handoff hint.
"$BIN" handoff new --project "$PROJECT" --goal "实现头像生成" \
  --from zcode --to dsh --parent-id "$HANDOFF_ID" --status ready_for_review --json > "$WORK/handoff-child.json"
CHILD_ID="$(python3 - "$WORK/handoff-child.json" "$HANDOFF_ID" <<'PY'
import json, sys
child = json.load(open(sys.argv[1]))
root_id = sys.argv[2]
assert child["parentId"] == root_id, child
assert child["topic"] == "avatar-gen", "topic must inherit from parent_id"
similar = child.get("similarHandoffs")
assert isinstance(similar, list) and any(item["id"] == root_id for item in similar), child
print(child["id"])
PY
)"
"$BIN" handoff list --project "$PROJECT" --topic avatar-gen --json > "$WORK/handoff-by-topic.json"
"$BIN" handoff list --project "$PROJECT" --query "头像" --limit 1 --json > "$WORK/handoff-query.json"
python3 - "$WORK/handoff-by-topic.json" "$WORK/handoff-query.json" <<'PY'
import json, sys
by_topic = json.load(open(sys.argv[1]))
assert len(by_topic) == 2 and all(item["topic"] == "avatar-gen" for item in by_topic), by_topic
queried = json.load(open(sys.argv[2]))
assert len(queried) == 1, queried
print("PASS  handoff task line: topic inherited, parent linked, filters/limit/similar hint work")
PY
if "$BIN" handoff list --project "$PROJECT" --status shipped >/dev/null 2>&1; then
  fail "invalid status filter must be refused"
fi
if "$BIN" handoff new --project "$PROJECT" --goal "Orphan" --from codex --parent-id ho-missing --json >/dev/null 2>&1; then
  fail "missing parent_id must be refused"
fi
grep -q "\\*\\*Topic\\*\\*: avatar-gen" "$PROJECT/.agenthub/handoffs/$CHILD_ID.md" || fail "markdown topic missing"
grep -q "\\*\\*Parent\\*\\*: $HANDOFF_ID" "$PROJECT/.agenthub/handoffs/$CHILD_ID.md" || fail "markdown parent missing"
pass "handoff task line: invalid filter, missing parent and markdown links verified"

# 4b. Self-registration of AgentHub's own MCP endpoint into an agent config.
"$BIN" collab register-mcp --agents codex --yes --json > "$WORK/register-mcp.json"
python3 - "$WORK/register-mcp.json" "$HOME_DIR/.codex/config.toml" <<'PY'
import json, sys
payload = json.load(open(sys.argv[1]))
assert payload["applied"] is True, payload
assert payload["result"]["status"] == "success", payload
text = open(sys.argv[2]).read()
assert "[mcp_servers.agenthub]" in text, text
assert payload["server"]["command"] in text, text
print("PASS  collab register-mcp: endpoint defined and distributed to codex")
PY

# 5. Real MCP stdio session: handshake, tools, handoff via MCP, plan-only change.
python3 - "$ROOT" "$WORK" "$PROJECT" <<'PY'
import json, os, subprocess, sys
root, work, project = sys.argv[1], sys.argv[2], sys.argv[3]
env = dict(os.environ)
proc = subprocess.Popen(
    [os.path.join(root, "target/debug/agenthub"), "mcp", "serve", "--project", project],
    stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, env=env,
)
requests = [
    {"jsonrpc": "2.0", "id": 1, "method": "initialize",
     "params": {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "collab-verify"}}},
    {"jsonrpc": "2.0", "method": "notifications/initialized"},
    {"jsonrpc": "2.0", "id": 2, "method": "tools/list"},
    {"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {"name": "agenthub_agents", "arguments": {}}},
    {"jsonrpc": "2.0", "id": 4, "method": "tools/call", "params": {"name": "agenthub_capabilities", "arguments": {"query": "agenthub"}}},
    {"jsonrpc": "2.0", "id": 5, "method": "tools/call", "params": {"name": "agenthub_health", "arguments": {"capability_id": "agenthub"}}},
    {"jsonrpc": "2.0", "id": 6, "method": "tools/call", "params": {"name": "agenthub_handoff_write",
        "arguments": {"goal": "MCP 写入的交接单", "from_agent": "zcode", "to_agent": "dsh",
                      "topic": "mcp-verify", "next_steps": ["复核后继续"]}}},
    {"jsonrpc": "2.0", "id": 7, "method": "tools/call", "params": {"name": "agenthub_handoff_read",
        "arguments": {"topic": "mcp-verify"}}},
    {"jsonrpc": "2.0", "id": 8, "method": "tools/call", "params": {"name": "agenthub_request_change",
        "arguments": {"kind": "install_skill", "skill": "agenthub", "agents": ["dsh"]}}},
]
out, err = proc.communicate("\n".join(json.dumps(r) for r in requests) + "\n", timeout=30)
assert proc.returncode == 0, f"mcp serve exited {proc.returncode}: {err}"
lines = [line for line in out.splitlines() if line.strip()]
assert len(lines) == 8, f"expected 8 responses (notification silent), got {len(lines)}: {out}"
responses = {json.loads(line)["id"]: json.loads(line) for line in lines}

assert responses[1]["result"]["protocolVersion"] == "2025-06-18"
assert responses[1]["result"]["serverInfo"]["name"] == "agenthub"
tools = [tool["name"] for tool in responses[2]["result"]["tools"]]
for name in ("agenthub_agents", "agenthub_capabilities", "agenthub_health",
             "agenthub_handoff_write", "agenthub_handoff_read", "agenthub_request_change"):
    assert name in tools, f"missing tool {name}: {tools}"

def payload(index):
    result = responses[index]["result"]
    assert result["isError"] is False, result
    return json.loads(result["content"][0]["text"])

agents = payload(3)
assert len(agents["agents"]) == 40
caps = payload(4)
assert caps["count"] >= 1 and any(skill["slug"] == "agenthub" for skill in caps["skills"]), caps
health = payload(5)
assert health["slug"] == "agenthub", health
written = payload(6)
assert written["goal"] == "MCP 写入的交接单" and written["nextSteps"] == ["复核后继续"], written
assert written["topic"] == "mcp-verify" and isinstance(written["similarHandoffs"], list), written
listed = payload(7)
assert listed["count"] == 1, listed
assert listed["handoffs"][0]["goal"] == "MCP 写入的交接单" and listed["handoffs"][0]["topic"] == "mcp-verify", listed
plan = payload(8)
assert plan["approvalRequired"] is True and plan["approvalState"] == "none", plan
assert plan["planHash"], plan
assert not os.path.exists(os.path.join(os.path.dirname(project), "home/.dsh/skills/agenthub/SKILL.md")), \
    "request_change must not write the target agent directory"
with open(os.path.join(work, "plan.env"), "w") as handle:
    handle.write(f"OPERATION_ID={plan['operationId']}\nPLAN_HASH={plan['planHash']}\n")
print("PASS  MCP stdio: handshake, 6 tools, read tools, handoff tools, request_change (planned only)")
PY

# 6. Human approval loop closes the plan generated by the agent.
# shellcheck disable=SC1091
. "$WORK/plan.env"
"$BIN" operations preview "$OPERATION_ID" --json > "$WORK/preview.json"
python3 - "$WORK/preview.json" "$PLAN_HASH" <<'PY'
import json, sys
data = json.load(open(sys.argv[1]))["data"]
assert data["status"] == "planned", data["status"]
assert data["plan"]["approvalState"] == "none", data["plan"]["approvalState"]
assert data["plan"]["planHash"] == sys.argv[2], "plan hash mismatch"
print("PASS  operations preview: planned, approval none, planHash matches")
PY
"$BIN" operations approve "$OPERATION_ID" --plan-hash "$PLAN_HASH" --json > "$WORK/approve.json"
TOKEN="$(python3 - "$WORK/approve.json" <<'PY'
import json, sys
data = json.load(open(sys.argv[1]))["data"]
assert data["approvalToken"], data
print(data["approvalToken"])
PY
)"
"$BIN" operations apply "$OPERATION_ID" --token "$TOKEN" --json > "$WORK/apply.json"
python3 - "$WORK/apply.json" "$HOME_DIR/.dsh/skills/agenthub/SKILL.md" <<'PY'
import json, os, sys
data = json.load(open(sys.argv[1]))["data"]
assert data["status"] == "success", data
assert [item["status"] for item in data["items"]] == ["success"], data["items"]
assert os.path.isfile(sys.argv[2]), "approved apply did not deploy the skill"
print("PASS  approve + apply: deployed after human approval")
PY

# 7. L3 verifier provenance + staleness after a simulated verifier upgrade.
python3 - "$HOME_DIR/.agenthub/agenthub.db" <<'PY'
import sqlite3, sys, uuid
db = sqlite3.connect(sys.argv[1])
db.execute(
    "INSERT INTO agent_versions (id, agent_id, version, previous_version, changed, evidence, detected_at) "
    "VALUES (?,?,?,?,?,?,?)",
    (str(uuid.uuid4()), "agent-dsh", "0.2.1", None, 0, "collab verify baseline", "2026-01-01T00:00:00Z"),
)
db.commit(); db.close()
PY
"$BIN" skills validate agenthub --agent codex --verifier-agent dsh --role reviewed \
  --case "跨 Agent 复核" --status passed --evidence "collab_verify.sh" --json > "$WORK/validate.json"
python3 - "$WORK/validate.json" <<'PY'
import json, sys
run = json.load(open(sys.argv[1]))
assert run["agentKey"] == "codex", run
assert run["verifierAgentKey"] == "dsh", run
assert run["verifierAgentVersion"] == "0.2.1", run
assert run["verifierRole"] == "reviewed", run
assert run["stale"] is False, run
print("PASS  cross-agent validation: verifier key/version/role recorded")
PY
python3 - "$HOME_DIR/.agenthub/agenthub.db" <<'PY'
import sqlite3, sys, uuid
db = sqlite3.connect(sys.argv[1])
db.execute(
    "INSERT INTO agent_versions (id, agent_id, version, previous_version, changed, evidence, detected_at) "
    "VALUES (?,?,?,?,?,?,?)",
    (str(uuid.uuid4()), "agent-dsh", "0.3.0", "0.2.1", 1, "collab verify simulated upgrade", "2026-01-01T00:00:01Z"),
)
db.commit(); db.close()
PY
"$BIN" health --json > "$WORK/health-after.json"
python3 - "$WORK/health-after.json" <<'PY'
import json, sys
overview = json.load(open(sys.argv[1]))
cap = next(item for item in overview["capabilities"] if item["slug"] == "agenthub")
run = cap["validations"][0]
assert run["stale"] is True, run
assert any("过期验收证据" in reason for reason in cap["reasons"]), cap["reasons"]
print("PASS  stale evidence: health downgraded and explained")
PY
"$BIN" health --agents --json > "$WORK/agents-health.json"
python3 - "$WORK/agents-health.json" <<'PY'
import json, sys
report = json.load(open(sys.argv[1]))
dsh = next(agent for agent in report["agents"] if agent["agentKey"] == "dsh")
assert dsh["staleValidationCount"] == 1, dsh
print("PASS  agent health: staleValidationCount=1 for the upgraded verifier")
PY

# 8. Concurrency: parallel MCP sessions must all succeed (runtime-lock retry).
python3 - "$ROOT" "$PROJECT" <<'PY'
import concurrent.futures, json, os, subprocess, sys
root, project = sys.argv[1], sys.argv[2]
binary = os.path.join(root, "target/debug/agenthub")
def write_one(index):
    proc = subprocess.Popen(
        [binary, "mcp", "serve", "--project", project],
        stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True,
    )
    requests = [
        {"jsonrpc": "2.0", "id": 1, "method": "initialize",
         "params": {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "parallel"}}},
        {"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {
            "name": "agenthub_handoff_write",
            "arguments": {"goal": f"parallel handoff {index}", "from_agent": "codex"},
        }},
    ]
    out, err = proc.communicate("\n".join(json.dumps(r) for r in requests) + "\n", timeout=30)
    if proc.returncode != 0:
        return False, err
    responses = [json.loads(line) for line in out.splitlines() if line.strip()]
    call = responses[-1]["result"]
    return call["isError"] is False, call["content"][0]["text"][:120]

with concurrent.futures.ThreadPoolExecutor(max_workers=6) as pool:
    results = list(pool.map(write_one, range(6)))
failed = [result for result in results if not result[0]]
assert not failed, f"parallel handoff writes failed: {failed}"
print("PASS  concurrency: 6 parallel MCP handoff writes all succeeded")
PY

# 9. Oversized MCP message is rejected without killing the stream.
python3 - "$ROOT" <<'PY'
import json, os, subprocess, sys
binary = os.path.join(sys.argv[1], "target/debug/agenthub")
proc = subprocess.Popen(
    [binary, "mcp", "serve"],
    stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True,
)
huge = json.dumps({"jsonrpc": "2.0", "id": 1, "method": "ping", "pad": "x" * (1024 * 1024 + 64)})
ping = json.dumps({"jsonrpc": "2.0", "id": 2, "method": "ping"})
out, err = proc.communicate(huge + "\n" + ping + "\n", timeout=30)
assert proc.returncode == 0, err
responses = [json.loads(line) for line in out.splitlines() if line.strip()]
assert len(responses) == 2, responses
assert responses[0]["error"]["code"] == -32600, responses[0]
assert responses[1]["result"] == {}, responses[1]
print("PASS  MCP limits: oversized message rejected, stream continues")
PY

echo
echo "ALL COLLAB VERIFICATION CHECKS PASSED"
