#!/usr/bin/env python3
"""Regenerate docs/THIRD_PARTY_NPM.txt and docs/THIRD_PARTY_RUST.txt.

Rust: reads resolved package metadata from `cargo metadata --locked`.
npm: reads `pnpm licenses list --prod --json` (production dependencies only).
"""
from __future__ import annotations

import json
import subprocess
from collections import defaultdict
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent


def write_grouped(path: Path, title: str, rows: list[tuple[str, str, str]]) -> None:
    grouped: dict[str, list[str]] = defaultdict(list)
    for name, version, license_expr in rows:
        grouped[license_expr or "UNKNOWN"].append(f"{name}@{version}")
    lines = [f"# {title}", ""]
    lines.append(f"Total: {len(rows)} package(s)")
    lines.append("")
    for license_expr in sorted(grouped):
        lines.append(f"## {license_expr} ({len(grouped[license_expr])})")
        lines.append("")
        for item in sorted(grouped[license_expr]):
            lines.append(f"- {item}")
        lines.append("")
    path.write_text("\n".join(lines).rstrip() + "\n", encoding="utf-8")


def main() -> None:
    cargo = subprocess.run(
        [str(ROOT / "scripts" / "cargo.sh"), "metadata", "--format-version", "1", "--locked"],
        cwd=ROOT,
        check=True,
        capture_output=True,
        text=True,
    )
    metadata = json.loads(cargo.stdout)
    rust_rows = []
    for package in metadata.get("packages", []):
        # Skip workspace members and path-only packages.
        if package.get("source") is None:
            continue
        rust_rows.append(
            (package["name"], package["version"], package.get("license") or "UNKNOWN")
        )
    write_grouped(ROOT / "docs" / "THIRD_PARTY_RUST.txt", "Rust dependencies (crates.io, all targets in Cargo.lock)", rust_rows)

    pnpm = subprocess.run(
        ["pnpm", "licenses", "list", "--prod", "--json"],
        cwd=ROOT,
        check=True,
        capture_output=True,
        text=True,
    )
    npm_data = json.loads(pnpm.stdout)
    npm_rows = []
    for license_expr, entries in npm_data.items():
        for entry in entries:
            for version in entry.get("versions", []):
                npm_rows.append((entry["name"], str(version), license_expr))
    write_grouped(ROOT / "docs" / "THIRD_PARTY_NPM.txt", "npm dependencies (production)", npm_rows)
    print(f"wrote docs/THIRD_PARTY_RUST.txt ({len(rust_rows)} packages) and docs/THIRD_PARTY_NPM.txt ({len(npm_rows)} packages)")


if __name__ == "__main__":
    main()
