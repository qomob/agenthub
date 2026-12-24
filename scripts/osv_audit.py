#!/usr/bin/env python3
"""Dependency vulnerability gate using the OSV API.

Scans Cargo.lock (crates.io) and pnpm-lock.yaml (npm) and fails when any
advisory is not covered by scripts/osv-allowlist.json. Network access is
required; run it in CI and optionally locally before a release.

Usage:
    python3 scripts/osv_audit.py
    python3 scripts/osv_audit.py --list   # print findings without failing
"""
from __future__ import annotations

import json
import re
import sys
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
ALLOWLIST_FILE = ROOT / "scripts" / "osv-allowlist.json"
OSV_BATCH = "https://api.osv.dev/v1/querybatch"


def cargo_packages() -> list[tuple[str, str]]:
    text = (ROOT / "Cargo.lock").read_text(encoding="utf-8")
    out = []
    for block in text.split("[[package]]")[1:]:
        name = re.search(r'^name = "([^"]+)"', block, re.M)
        version = re.search(r'^version = "([^"]+)"', block, re.M)
        source = re.search(r'^source = "([^"]+)"', block, re.M)
        if name and version and source and "crates.io" in source.group(1):
            out.append((name.group(1), version.group(1)))
    return sorted(set(out))


def npm_packages() -> list[tuple[str, str]]:
    """Parse package keys from the pnpm v9 lockfile without a YAML dependency."""
    lines = (ROOT / "pnpm-lock.yaml").read_text(encoding="utf-8").splitlines()
    out = []
    in_packages = False
    pattern = re.compile(
        r"^  '?((?:@[^/'\s]+/)?[^@'\s]+)@([0-9][^'\s(]*)(?:\([^)]*\))?'?:\s*$"
    )
    for line in lines:
        if line.startswith("packages:"):
            in_packages = True
            continue
        if in_packages:
            if line and not line.startswith(" "):
                break
            match = pattern.match(line)
            if match:
                out.append((match.group(1), match.group(2)))
    return sorted(set(out))


def query_osv(queries: list[dict]) -> list[dict]:
    results: list[dict] = []
    for start in range(0, len(queries), 500):
        chunk = queries[start : start + 500]
        request = urllib.request.Request(
            OSV_BATCH,
            data=json.dumps({"queries": chunk}).encode("utf-8"),
            headers={"Content-Type": "application/json"},
        )
        with urllib.request.urlopen(request, timeout=60) as response:
            results.extend(json.load(response).get("results", []))
    return results


def main() -> int:
    list_only = "--list" in sys.argv
    packages = [("crates.io", name, version) for name, version in cargo_packages()]
    packages += [("npm", name, version) for name, version in npm_packages()]
    queries = [
        {"package": {"ecosystem": ecosystem, "name": name}, "version": version}
        for ecosystem, name, version in packages
    ]
    results = query_osv(queries)

    allowlist = {}
    if ALLOWLIST_FILE.is_file():
        for entry in json.loads(ALLOWLIST_FILE.read_text(encoding="utf-8")).get("advisories", []):
            allowlist[(entry["ecosystem"], entry["package"], entry["id"])] = entry.get("reason", "")

    findings = []
    for (ecosystem, name, version), result in zip(packages, results):
        for vuln in result.get("vulns", []):
            vuln_id = vuln["id"]
            findings.append(
                {
                    "ecosystem": ecosystem,
                    "package": name,
                    "version": version,
                    "id": vuln_id,
                    "summary": vuln.get("summary", ""),
                    "allowlisted": (ecosystem, name, vuln_id) in allowlist,
                }
            )

    print(f"OSV audit: {len(packages)} packages scanned, {len(findings)} advisory hit(s)")
    blocking = []
    for finding in findings:
        status = "allowed" if finding["allowlisted"] else "BLOCK"
        print(
            f"  [{status}] {finding['ecosystem']}:{finding['package']}@{finding['version']} "
            f"{finding['id']} — {finding['summary']}"
        )
        if not finding["allowlisted"]:
            blocking.append(finding)

    if blocking and not list_only:
        print(
            f"\nFAIL: {len(blocking)} unallowlisted advisor{'y' if len(blocking) == 1 else 'ies'}. "
            "Upgrade the dependency or document the accepted risk in scripts/osv-allowlist.json."
        )
        return 1
    print("PASS: no unallowlisted advisories")
    return 0


if __name__ == "__main__":
    sys.exit(main())
