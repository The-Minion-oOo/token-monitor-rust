"""Check the provider matrix against a local checkout of the reference release."""

import argparse
import json
import re
import subprocess
from pathlib import Path


REFERENCE_TAG = "v0.108.0"
REFERENCE_COMMIT = "ef5387ae6b5f3fb0a00cbf2343cf9f18bdf1d7d4"
ROOT = Path(__file__).resolve().parents[1]


def git(repo, *args):
    return subprocess.check_output(["git", "-C", str(repo), *args], encoding="utf-8")


def reference_file(repo, path):
    return git(repo, "show", f"{REFERENCE_COMMIT}:{path}")


def cells(row):
    return [cell.strip() for cell in row.strip().strip("|").split("|")]


def check_coverage(reference):
    commit = git(reference, "rev-parse", f"{REFERENCE_TAG}^{{commit}}").strip()
    if commit != REFERENCE_COMMIT:
        raise SystemExit(f"Expected {REFERENCE_COMMIT} at {REFERENCE_TAG}, found {commit}")

    published = []
    for line in reference_file(reference, "README.md").splitlines():
        if line.startswith("| <img"):
            _, tool, _, usage, limits, details = cells(line)
            published.append((tool, usage == "✅", limits == "✅", details == "✅"))

    documented = []
    usage_ids = []
    limit_ids = []
    checklist = (ROOT / "docs/PARITY_CHECKLIST.md").read_text(encoding="utf-8")
    step_ids = set(re.findall(r"\*\*(\d+\.\d+) ", checklist))
    matrix = (ROOT / "docs/PROVIDER_COVERAGE.md").read_text(encoding="utf-8")
    for line in matrix.splitlines():
        if not line.startswith("| ") or line.startswith(("| Tool |", "| --- ")):
            continue
        tool, source, usage, limits, details, steps = cells(line)
        usage_names = re.findall(r"`([^`]+)`", usage)
        limit_names = re.findall(r"`([^`]+)`", limits)
        if not source or not set(steps.split(", ")).issubset(step_ids):
            raise SystemExit(f"{tool} needs a source and valid checklist steps")
        if details not in {"Yes", "—"}:
            raise SystemExit(f"Invalid session-detail flag for {tool}: {details}")
        documented.append((tool, bool(usage_names), bool(limit_names), details == "Yes"))
        usage_ids.extend(usage_names)
        limit_ids.extend(limit_names)

    if documented != published:
        different = set(documented).symmetric_difference(published)
        raise SystemExit(
            "Published and documented rows differ in count, order or flags: "
            f"{sorted(different)}"
        )

    for ids, path in (
        (usage_ids, "src/shared/clientCatalog.js"),
        (limit_ids, "src/shared/limits/providers.js"),
    ):
        catalog = re.findall(r"^\s*\{ id: '([^']+)'", reference_file(reference, path), re.M)
        if ids != catalog:
            raise SystemExit(f"IDs in {path} do not match the documented IDs in catalog order")

    return {
        "reference_commit": commit,
        "tool_rows": len(published),
        "usage_rows": sum(usage for _, usage, _, _ in published),
        "limits_rows": sum(limits for _, _, limits, _ in published),
        "limits_only_rows": sum(limits and not usage for _, usage, limits, _ in published),
        "session_detail_rows": sum(details for _, _, _, details in published),
        "usage_ids": len(usage_ids),
        "limits_ids": len(limit_ids),
    }


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("reference", type=Path, help="path to Javis's Git checkout")
    args = parser.parse_args()
    print(json.dumps(check_coverage(args.reference), indent=2))
