"""Check the provider matrix against a local checkout of the reference release."""

import argparse
import json
import re
import subprocess
from pathlib import Path


REFERENCE_TAG = "v0.108.0"
REFERENCE_COMMIT = "ef5387ae6b5f3fb0a00cbf2343cf9f18bdf1d7d4"
ROOT = Path(__file__).resolve().parents[1]
USAGE_STEPS = {"7.5", *(f"11.{index}" for index in range(2, 11))}
QUOTA_STEPS = {"10.1", "10.2", "11.11", "11.12", "11.13"}
# Tools and limits a later release added. They leave these lists when the reference moves to it.
LATER_USAGE = {"Raven": "raven", "Augment Code": "augment"}
LATER_LIMITS = {"Gemini app": "gemini", "Hermes Agent": "hermes", "Vercel": "vercel"}
QUOTA_ALIASES = {
    "claude-web": "claude",
    "alibaba-token": "alibaba",
    "alibaba-token-cn": "alibaba",
    "alibaba-token-international": "alibaba",
    "alibaba-coding": "alibaba",
    "alibaba-team": "alibaba",
    "trae-web": "trae",
    "openrouter-credits": "openrouter",
    "ollama-web": "ollama",
    "kimi-web": "kimi",
    "kiro-cli": "kiro",
    "minimax-code": "minimax",
    "minimax-code-cn": "minimax",
    "deepseek-web": "deepseek",
    "grok-cli": "grok",
    "newapi-account": "thirdparty",
    "newapi-key": "thirdparty",
    "sub2api": "thirdparty",
    "custom-balance": "thirdparty",
    "zai-cn": "zai",
    "mimo-console": "mimo",
    "mimo-plan-cn": "mimo",
    "minimax-balance": "minimax",
    "minimax-balance-cn": "minimax",
    "minimax-cn": "minimax",
    "muse-web": "muse",
    "opencode-console": "opencode",
    "workbuddy-international": "workbuddy",
}


def git(repo, *args):
    return subprocess.check_output(["git", "-C", str(repo), *args], encoding="utf-8")


def reference_file(repo, path):
    return git(repo, "show", f"{REFERENCE_COMMIT}:{path}")


def cells(row):
    return [cell.strip() for cell in row.strip().strip("|").split("|")]


def evidence_links(tool, evidence):
    links = {}
    docs = ROOT / "docs"
    for link in evidence.split(" · "):
        match = re.fullmatch(r"\[([^\]]+)\]\(([^)#]+)(?:#([^)]*))?\)", link)
        if not match:
            raise SystemExit(f"Invalid evidence link for {tool}: {link}")
        label, filename, anchor = match.groups()
        target = docs / filename
        if label in links or target.parent != docs or target.suffix != ".md" or not target.is_file():
            raise SystemExit(f"Duplicate label or missing document for {tool}: {link}")
        if label == "Limits open":
            if anchor != "account-work-still-open" or not re.search(
                r"^## Account work still open$", target.read_text(encoding="utf-8"), re.M
            ):
                raise SystemExit(f"Missing open account section for {tool}: {link}")
        elif anchor is not None:
            raise SystemExit(f"Expected the full fixture report for {tool}: {link}")
        links[label] = filename
    return links


def check_rust_catalog(usage_ids, limit_ids, limits_open):
    usage = (ROOT / "src/scanner_report.rs").read_text(encoding="utf-8")
    variants = usage.partition("pub const ALL:")[2].partition("];")[0]
    variants = re.findall(r"Self::(\w+),", variants)
    id_method = usage.partition("pub const fn id(")[2].partition("\n    }")[0]
    ids = dict(re.findall(r'Self::(\w+) => "([^"]+)"', id_method))
    if sorted(variants) != sorted(ids) or sorted(ids.values()) != sorted(usage_ids):
        raise SystemExit("Rust usage IDs differ from the pinned provider matrix")

    limits = (ROOT / "src/windows/tool_limits.rs").read_text(encoding="utf-8")
    providers = re.findall(r'Provider::new\(\s*"([^"]+)",\s*"[^"]+",\s*Source::(\w+)', limits)
    pending = [provider for provider, source in providers if source == "Pending"]
    if sorted(pending) != sorted(limits_open):
        raise SystemExit("Open quota IDs differ from the Rust account connections")
    active = {provider for provider, source in providers if source != "Pending"}
    # A plugin adds it, so it is in PLUGIN_COMPATIBILITY.md.
    active.discard("openai-credits")
    if missing := (QUOTA_ALIASES.keys() | {"ollama"}) - active:
        raise SystemExit(f"Missing Rust quota connection routes: {sorted(missing)}")
    canonical = {QUOTA_ALIASES.get(provider, provider) for provider in active}
    if canonical | {"claude", "codex"} != set(limit_ids) - set(limits_open):
        raise SystemExit("Implemented quota rows differ from the Rust account connections")


def check_evidence(tool, evidence, steps, reports, has_usage, has_limits, has_turns):
    links = evidence_links(tool, evidence)
    if missing := (set(steps) & (USAGE_STEPS | QUOTA_STEPS)) - reports.keys():
        raise SystemExit(f"Missing checklist results link for {tool}: {sorted(missing)}")
    usage = [reports[step] for step in steps if step in USAGE_STEPS]
    quota = {step: reports[step] for step in steps if step in QUOTA_STEPS}
    if len(usage) != int(has_usage) or has_limits != bool(quota) or (has_turns and not usage):
        raise SystemExit(f"Evidence steps do not match the published capabilities for {tool}")
    if tool == "Ollama" and quota.keys() != {"11.12", "11.13"}:
        raise SystemExit("Ollama needs both the cloud and web quota checks")

    expected = {}
    if has_usage:
        expected["Usage"] = usage[0]
    if has_turns:
        expected["Turns"] = usage[0]
    quota_open = "Limits open" in links
    if set(quota) == {"11.12", "11.13"}:
        expected.update({"Limits (cloud)": quota["11.12"], "Limits (web)": quota["11.13"]})
    elif len(quota) == 1:
        expected["Limits open" if quota_open else "Limits"] = next(iter(quota.values()))
    elif quota:
        raise SystemExit(f"Unexpected quota steps for {tool}: {list(quota)}")
    if links != expected:
        raise SystemExit(f"Evidence links do not match the checklist reports for {tool}: {expected}")
    return quota_open


def check_coverage(reference):
    try:
        commit = git(reference, "rev-parse", "--verify", f"{REFERENCE_COMMIT}^{{commit}}").strip()
    except subprocess.CalledProcessError as error:
        raise SystemExit(f"Fetch {REFERENCE_TAG} ({REFERENCE_COMMIT}) in the reference checkout") from error
    if git(reference, "tag", "--list", REFERENCE_TAG).strip():
        tagged = git(reference, "rev-parse", f"{REFERENCE_TAG}^{{commit}}").strip()
        if tagged != commit:
            raise SystemExit(f"Expected {commit} at {REFERENCE_TAG}, found {tagged}")

    published = []
    for line in reference_file(reference, "README.md").splitlines():
        if line.startswith("| <img"):
            _, tool, _, usage, limits, details = cells(line)
            published.append((tool, usage == "✅", limits == "✅", details == "✅"))

    documented = []
    usage_ids = []
    limit_ids = []
    limits_open = []
    limit_rows_open = 0
    checklist = (ROOT / "docs/PARITY_CHECKLIST.md").read_text(encoding="utf-8")
    step_ids = set(re.findall(r"\*\*(\d+\.\d+) ", checklist))
    reports = dict(re.findall(r"^- \[[ x]\] \*\*(\d+\.\d+) .*?\[Results\]\(([^)]+\.md)\)", checklist, re.M))
    matrix = (ROOT / "docs/PROVIDER_COVERAGE.md").read_text(encoding="utf-8")
    for line in matrix.splitlines():
        if not line.startswith("| ") or line.startswith(("| Tool |", "| --- ")):
            continue
        tool, source, usage, limits, details, steps, evidence = cells(line)
        usage_names = re.findall(r"`([^`]+)`", usage)
        limit_names = re.findall(r"`([^`]+)`", limits)
        if len(usage_names) not in (0, 2 if tool == "Qoder" else 1):
            raise SystemExit(f"Unexpected number of usage IDs for {tool}")
        if len(limit_names) not in (0, 2 if tool == "ZCode / GLM" else 1):
            raise SystemExit(f"Unexpected number of quota IDs for {tool}")
        steps = steps.split(", ")
        if not source or not set(steps).issubset(step_ids):
            raise SystemExit(f"{tool} needs a source and valid checklist steps")
        if details not in {"Yes", "—"}:
            raise SystemExit(f"Invalid session-detail flag for {tool}: {details}")
        if check_evidence(tool, evidence, steps, reports, bool(usage_names), bool(limit_names), details == "Yes"):
            limit_rows_open += 1
            limits_open.extend(limit_names)
        documented.append((tool, bool(usage_names), bool(limit_names), details == "Yes"))
        usage_ids.extend(usage_names)
        limit_ids.extend(limit_names)

    check_rust_catalog(usage_ids, limit_ids, limits_open)
    documented = [
        (tool, usage, limits and tool not in LATER_LIMITS, details)
        for tool, usage, limits, details in documented
        if tool not in LATER_USAGE
    ]
    documented = [row for row in documented if row[1] or row[2]]
    limit_ids = [limit for limit in limit_ids if limit not in LATER_LIMITS.values()]
    usage_ids = [usage for usage in usage_ids if usage not in LATER_USAGE.values()]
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
        "windows_usage_fixture_rows": sum(usage for _, usage, _, _ in documented),
        "windows_detail_fixture_rows": sum(details for _, _, _, details in documented),
        "windows_limits_fixture_rows": sum(limits for _, _, limits, _ in documented) - limit_rows_open,
        "windows_limits_open_rows": limit_rows_open,
        "windows_limits_open_ids": len(limits_open),
    }


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("reference", type=Path, help="path to Javis's Git checkout")
    args = parser.parse_args()
    print(json.dumps(check_coverage(args.reference), indent=2))
