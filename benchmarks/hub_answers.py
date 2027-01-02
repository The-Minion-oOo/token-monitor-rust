"""Gives the Hub of the original Token Monitor and ours the same made-up devices and compares every answer.

It starts both Hubs on this computer in temporary folders and ends with an error if they differ in
something that isn't in EXPECTED. Run it for every new version of the original app.
"""

import argparse
import datetime as dt
import json
import os
import re
import secrets
import socket
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.request
from pathlib import Path

# Differences that are meant, as they stand in the output.
EXPECTED = [
    (r"\.(deployment|license|source|coverage): only in ours", "what our Hub says about itself"),
    (r"\.runtime: ", "the name of the program"),
    (r"\.(deviceHistoryRevision|historyRevision)\b", "both only count changes"),
    (r"\.subscriptionsUpdatedAt: ", "the time of the answer"),
    (r"\.ageMs: only in original", "follows from receivedAt"),
    (r"\.(historyAvailable|historyThrough): only in ours", "more about the history"),
    (r"\.historyPreview\.daily\[\]\.messages: only in ours", "the original counts them only in the full history"),
    (r"\.trackedClients\[\]: ", "another order"),
    (r"\.limits\.providers\[\]\.sourceDeviceId: ", "two devices with the same reading"),
    (r"\.summary\.activeDaysComplete: only in original", "readers take it from the days"),
    (r"\.(perClient|perModel)\..*\.unclassifiedTokens: only in original", "the total without its parts, which readers work out"),
    (r"\.devices\[\]\.(agentVersion|hostname|platform): only in ours", "kept through an update of the limits"),
]
# Only after a restart.
NOT_SAVED = [
    (r"\.(liveActivity|turnEnded|waitingForInput): only in original", "whether a session runs is old by then"),
    (r"\.(accountEmail|accountName): only in original", "ours doesn't write them into a file"),
    (r"\.balance\.\w+: only in original", "ours doesn't write what was spent into a file"),
]
# Their values always differ.
SKIPPED = {
    "updatedAt", "generatedAt", "receivedAt", "serverTime", "hubBuild", "uptimeSeconds", "uptime",
    "revision", "instanceId", "startedAt", "now", "lastSeenAt",
}  # fmt: skip
# The Hub writes new devices in rounds of half a minute.
ROUND = 32
SECRET = secrets.token_urlsafe(24)
ORIGINAL = """
const path = require('node:path');
const [root, port, dataFile] = process.argv.slice(1);
const { createHub } = require(path.join(root, 'src/hub/server.js'));
createHub({ port: Number(port), host: '127.0.0.1', secret: process.env.TOKEN_MONITOR_SECRET, dataFile }).start();
"""
NOW = dt.datetime.now().astimezone()


def iso(at):
    return at.astimezone(dt.timezone.utc).strftime("%Y-%m-%dT%H:%M:%S.000Z")


def ago(**time_ago):
    return iso(NOW - dt.timedelta(**time_ago))


def ahead(**time_ahead):
    return iso(NOW + dt.timedelta(**time_ahead))


def day(ago=0):
    return (NOW - dt.timedelta(days=ago)).strftime("%Y-%m-%d")


def price(tokens):
    return round(tokens / 2.5e6, 4)


def made_up_hash(letter):
    return "sha256:" + letter * 64


def session(client, identity, total, model, **more):
    row = {
        "client": client, "sessionId": identity, "totalTokens": total, "costUsd": price(total),
        "messageCount": 7, "inputTokens": total // 10, "outputTokens": total // 20,
        "cacheReadTokens": total - total // 10 - total // 20, "cacheWriteTokens": 0,
        "reasoningTokens": 5, "timedOutputTokens": total // 40, "timedDurationMs": 4200,
        "startedAt": ago(hours=3), "lastUsedAt": ago(minutes=2), "models": {model: total},
        "modelCosts": {model: price(total)},
        "providers": {"openai" if client == "codex" else "anthropic": total},
    }  # fmt: skip
    return f"{client}:{identity}", row | more


def sessions(tag, scale):
    one = f"{tag}1111111-1111-4111-8111-111111111111"
    two = f"{tag}2222222-2222-4222-8222-222222222222"
    shop = {"projectId": made_up_hash("b"), "projectLabel": "shop"}
    app = {"projectId": made_up_hash("a"), "projectLabel": "Token Monitor"}
    return dict([
        session(
            "codex", one, scale, "gpt-5.6-terra", turnEnded=False, waitingForInput=True,
            liveActivity={"state": "waiting", "observedAt": ago(seconds=4)}, title="A title",
            contextTokens=190867, contextWindow=950000, latestModel="gpt-5.6-terra",
            reasoningEffort="high", nativeSessionId=one, **app,
        ),
        session(
            "codex", two, scale // 2, "gpt-5.6-terra", turnEnded=True, parentSessionId=one,
            sessionKind="background-review", **app,
        ),
        session(
            "claude", f"{tag}-claude-one", scale // 3, "claude-opus-5-5",
            liveActivity={"state": "running", "observedAt": ago(seconds=2)},
            promptCache={"observedAt": ago(seconds=20), "ttlSeconds": 3600},
            reasoningEffort="max", latestModel="claude-opus-5-5", contextTokens=5000,
            contextWindow=200000, t3ThreadId=f"{tag}3333333-3333-4333-8333-333333333333",
            modelTokenComponents={"claude-opus-5-5": {
                "totalTokens": 100, "inputTokens": 30, "cacheReadTokens": 40,
                "cacheWriteTokens": 10, "outputTokens": 20,
            }},
            **shop,
        ),
        session("opencode", f"{tag}-open", scale // 4, "glm-5", archived=True, unpricedTokens=scale // 8),
        session("newtool", f"{tag}-new", 50, "some-new-model"),
    ])  # fmt: skip


def add(totals, name, value):
    totals[name] = round(totals.get(name, 0) + value, 4)


def period(tag, scale, with_sessions=True):
    rows = sessions(tag, scale)
    timed = {"timedTokens": scale, "timedOutputTokens": scale // 40, "timedDurationMs": 9000}
    result = timed | {
        "unpricedTokens": scale // 8,
        "capabilities": {"tokenComponents": True, "throughput": True},
        "clientUnpricedTokens": {"opencode": scale // 8},
        "modelUnpricedTokens": {"glm-5": scale // 8},
        "modelThroughput": {"gpt-5.6-terra": timed},
        "clientMessages": {},
        "providers": {},
        "projects": {
            "token monitor": {
                "label": "Token Monitor", "tokens": scale + scale // 2, "costUsd": 1.5,
                "clients": {"codex": scale + scale // 2},
                "models": {"gpt-5.6-terra": scale + scale // 2},
            },
            "shop": {
                "label": "shop", "tokens": scale // 3, "costUsd": 0.2,
                "clients": {"claude": scale // 3}, "models": {"claude-opus-5-5": scale // 3},
            },
        },
    }  # fmt: skip
    parts = {
        "totalTokens": "s", "costUsd": "Costs", "cacheReadTokens": "CacheReads",
        "cacheWriteTokens": "CacheWrites", "outputTokens": "Outputs",
    }  # fmt: skip
    for row in rows.values():
        client, model = row["client"], next(iter(row["models"]))
        for name in [*parts, "inputTokens"]:
            add(result, name, row[name])
        for name, ending in parts.items():
            add(result.setdefault("client" + ending, {}), client, row[name])
            add(result.setdefault("model" + ending, {}), model, row[name])
        add(result.setdefault("clientModels", {}).setdefault(client, {}), model, row["totalTokens"])
        add(result.setdefault("clientModelCosts", {}).setdefault(client, {}), model, row["costUsd"])
    if with_sessions:
        result["sessions"] = rows
    return result


def limits():
    read = iso(NOW)

    def window(kind, used, hours, minutes, **more):
        return {
            "kind": kind, "usedPercent": used, "remainingPercent": 100 - used,
            "resetsAt": ahead(hours=hours), "windowMinutes": minutes,
        } | more  # fmt: skip

    def account(provider, key, source, windows, status="ok", **more):
        return {
            "provider": provider, "status": status, "accountKey": made_up_hash(key),
            "source": source, "updatedAt": read, "windows": windows,
        } | more  # fmt: skip

    credits = {
        "kind": "billing", "label": "credits", "remaining": 12.5, "currency": "CNY",
        "showMeter": False, "unit": "credits",
    }  # fmt: skip
    balance = {
        "amount": 12.5, "currency": "CNY", "todaySpend": 0.5, "monthSpend": 3, "allTimeSpend": 9,
        "trackingSince": ago(days=40), "monthSinceTracking": False,
    }  # fmt: skip
    spend = {
        "kind": "billing", "usedPercent": 30, "remainingPercent": 70, "used": 3, "limit": 10,
        "currency": "USD",
    }  # fmt: skip
    fable = window("weekly", 11, 90, 10080, label="Fable", limitId="fable", additional=True)
    return {
        "updatedAt": read,
        "refreshMs": 300000,
        "providers": [
            account(
                "claude", "c", "oauth",
                [window("session", 42, 3, 300), window("weekly", 20, 90, 10080), fable],
                accountEmail="made.up@example.com", accountName="Made Up", planLabel="Max 20x",
                resetCredits={"availableCount": 2, "expirations": [ahead(days=9)]},
            ),
            account(
                "codex", "d", "cli",
                [window("session", 28, 3, 300), window("weekly", 42, 70, 10080)],
                accountLabel="Team", planLabel="Pro 20x", workspaceKind="business",
                resetCredits={"availableCount": 1},
            ),
            account("deepseek", "e", "api", [credits], balance=balance),
            account(
                "openrouter", "f", "api", [spend], balanceUsd=4.2,
                usageSummary={"todayUsd": 1, "monthUsd": 3},
            ),
            account("antigravity", "1", "rpc", [], "error", actionRequired="accountVerification"),
            account("copilot", "2", "api", [], "unauthorized"),
        ],
    }  # fmt: skip


def split(tokens, one, other):
    more = tokens * 2 // 3
    less = tokens - more
    return {one: {"tokens": more, "cost": price(more)}, other: {"tokens": less, "cost": price(less)}}


def history(scale):
    daily, months = [], {}
    for before in range(75, -1, -1):
        tokens = scale * (1 + before % 5)
        daily.append({
            "date": day(before), "tokens": tokens, "cost": price(tokens), "messages": 10 + before,
            "activeTimeMs": 60000 * (before + 1), "perClient": split(tokens, "codex", "claude"),
            "perModel": split(tokens, "gpt-5.6-terra", "claude-opus-5-5"),
        })  # fmt: skip
    for row in daily:
        name = row["date"][:7]
        month = months.setdefault(name, {"month": name, "perClient": {}, "perModel": {}})
        for field in ("tokens", "cost", "activeTimeMs"):
            add(month, field, row[field])
        for field in ("perClient", "perModel"):
            for key, used in row[field].items():
                total = month[field].setdefault(key, {})
                add(total, "tokens", used["tokens"])
                add(total, "cost", used["cost"])
    total = sum(row["tokens"] for row in daily)
    summary = {
        "totalTokens": total, "totalCost": price(total), "activeDays": len(daily),
        "activeDaysComplete": True, "messages": 900, "activeTimeMs": 99,
    }  # fmt: skip
    return {"daily": daily, "monthly": list(months.values()), "summary": summary}


def device(identity, tag, platform, system, kind, scale):
    midnight = (NOW + dt.timedelta(days=1)).replace(hour=0, minute=0, second=0, microsecond=0)
    next_month = (NOW.replace(day=1) + dt.timedelta(days=32)).replace(day=1)
    next_month = next_month.replace(hour=0, minute=0, second=0, microsecond=0)
    codex = {
        "overall": "healthy",
        "source": {"state": "detected", "detectedCount": 1, "checkedCount": 1},
        "collection": {"state": "ok", "lastAttemptAt": iso(NOW), "lastSuccessAt": iso(NOW)},
        "data": {"liveTokens": 5, "lastActivityDay": day()},
    }
    return {
        "deviceId": identity, "hostname": f"{identity}.local", "platform": platform,
        "osName": system, "osVersion": "26.0", "osRelease": "1", "deviceKind": kind,
        "agentVersion": "0.118.0", "agentRuntime": "electron-widget",
        "syncUploadIntervalMs": 600000, "projectsEnabled": True, "updatedAt": iso(NOW),
        "generatedAt": iso(NOW), "trackedClients": ["codex", "claude", "opencode", "newtool"],
        "clientStatus": {"codex": "active", "claude": "active", "opencode": "waiting", "gemini": "missing"},
        "clientHealth": {"version": 1, "observedAt": iso(NOW), "clients": {"codex": codex}},
        "wslStatus": {"enabled": True, "state": "ok", "distros": ["Ubuntu"]},
        "today": period(tag, scale), "month": period(tag, scale * 22),
        "allTime": period(tag, scale * 300, with_sessions=False),
        "periodWindows": {
            "timeZone": "America/Chicago",
            "today": {"key": day(), "endsAt": iso(midnight)},
            "month": {"key": day()[:7], "endsAt": iso(next_month)},
        },
        "historyAvailable": True, "history": history(scale), "limits": limits(),
    }  # fmt: skip


def plain(value):
    """Without what is empty and the order of the devices, which mean nothing to a reader."""
    if isinstance(value, dict):
        fields = ((name, plain(field)) for name, field in value.items())
        return {name: field for name, field in fields if field not in ({}, [], "", 0, None, False)}
    if isinstance(value, list):
        value = [plain(row) for row in value]
        devices = value and all(isinstance(row, dict) and "deviceId" in row for row in value)
        return sorted(value, key=lambda row: row["deviceId"]) if devices else value
    if isinstance(value, str) and value.endswith(".000Z"):
        return value[:-5] + "Z"
    return value


def differences(original, ours, at=""):
    def short(value):
        return json.dumps(value, ensure_ascii=False)[:90]

    numbers = isinstance(original, (int, float)) and isinstance(ours, (int, float))
    if isinstance(original, dict) and isinstance(ours, dict):
        for name in sorted(original.keys() | ours.keys()):
            if name not in ours:
                yield f"{at}.{name}: only in original = {short(original[name])}"
            elif name not in original:
                yield f"{at}.{name}: only in ours = {short(ours[name])}"
            elif name not in SKIPPED:
                yield from differences(original[name], ours[name], f"{at}.{name}")
    elif isinstance(original, list) and isinstance(ours, list):
        if len(original) != len(ours):
            yield f"{at}: {len(original)} rows in original, {len(ours)} in ours"
        for one, other in zip(original, ours):
            yield from differences(one, other, f"{at}[]")
    elif original != ours and not (numbers and abs(original - ours) < 1e-6):
        yield f"{at}: original {short(original)}, ours {short(ours)}"


def ask(port, method, path, body=None, secret=SECRET):
    headers = {"Content-Type": "application/json"}
    if secret:
        headers["Authorization"] = f"Bearer {secret}"
    data = None if body is None else json.dumps(body).encode()
    request = urllib.request.Request(f"http://127.0.0.1:{port}{path}", data, headers, method=method)
    opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
    try:
        with opener.open(request, timeout=10) as answer:
            status, text = answer.status, answer.read()
    except urllib.error.HTTPError as error:
        status, text = error.code, error.read()
    try:
        return status, json.loads(text)
    except ValueError:
        return status, text.decode(errors="replace")


def free_port():
    with socket.socket() as probe:
        probe.bind(("127.0.0.1", 0))
        return probe.getsockname()[1]


class Hubs:
    def __init__(self, source, program, folder):
        self.ports = [free_port(), free_port()]
        kept = ("SYSTEMROOT", "PATH", "TEMP", "TMP")
        own = dict.fromkeys(("HOME", "USERPROFILE", "APPDATA", "LOCALAPPDATA"), str(folder))
        own |= {name: os.environ[name] for name in kept if name in os.environ}
        original = ["node", "-e", ORIGINAL, str(source), str(self.ports[0]), str(folder / "original.json")]
        ours = [str(program), "--bind", f"127.0.0.1:{self.ports[1]}", "--state-dir", str(folder / "ours")]
        self.commands = [
            (original, own | {"TOKEN_MONITOR_SECRET": SECRET}),
            (ours, own | {"TOKEN_MONITOR_RUST_HUB_SECRET": SECRET}),
        ]
        self.folder, self.running, self.unexpected = folder, [], 0

    def start(self):
        quiet = {"stdout": subprocess.DEVNULL, "stderr": subprocess.DEVNULL, "cwd": self.folder}
        for command, environment in self.commands:
            self.running.append(subprocess.Popen(command, env=environment, **quiet))
        for port, program in zip(self.ports, self.running):
            for _ in range(100):
                if program.poll() is not None:
                    sys.exit(f"A Hub ended with {program.returncode}.")
                try:
                    ask(port, "GET", "/api/health")
                    break
                except OSError:
                    time.sleep(0.1)
            else:
                sys.exit("A Hub did not start.")

    def stop(self):
        for program in self.running:
            program.kill()
            program.wait()
        self.running.clear()

    def send(self, method, path, body):
        statuses = [ask(port, method, path, body)[0] for port in self.ports]
        if statuses != [200, 200]:
            sys.exit(f"{method} {path} was answered with {statuses}.")

    def compare(self, name, path, method="GET", secret=SECRET, expected=EXPECTED):
        (status, original), (other, ours) = (
            ask(port, method, path, secret=secret) for port in self.ports
        )
        found = dict.fromkeys(differences(plain(original), plain(ours)))
        unexpected = {}
        for row in found:
            if not any(re.search(pattern, row) for pattern, _ in expected):
                unexpected.setdefault(row.split(": ")[0], row)
        if status != other:
            unexpected["status"] = f"status {status} in original, {other} in ours"
        self.unexpected += len(unexpected)
        print(f"{'DIFFERS' if unexpected else 'same':8} {name}")
        for row in unexpected.values():
            print(f"         {row}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--original", type=Path, required=True, help="source of the original app")
    parser.add_argument("--hub", type=Path, required=True, help="our token-monitor-hub program")
    options = parser.parse_args()
    laptop = device("studio-laptop", "a", "darwin-arm64", "macOS", "laptop", 820000)
    tower = device("build-tower", "b", "linux-x64", "Ubuntu", "desktop", 2400000)
    tower["updatedAt"] = tower["generatedAt"] = ago(seconds=30)
    plan = {
        "id": "sub_1", "provider": "codex", "planName": "Plus", "amountMinor": 2000,
        "currency": "usd", "startDate": "2026-05-04",
    }  # fmt: skip
    with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as folder:
        hubs = Hubs(options.original.resolve(), options.hub.resolve(), Path(folder))
        try:
            hubs.start()
            for row in (laptop, tower):
                hubs.send("POST", "/api/ingest", row)
            plans = {"subscriptions": [plan], "baseUpdatedAt": ""}
            hubs.send("PUT", "/api/v2/subscriptions", plans)
            time.sleep(1)
            paths = [
                "health", "status", "stats", "devices", "history", "subscriptions", "v2/summary",
                "all-time-projects?deviceId=studio-laptop", "system", "sync/settings/modelAliases",
                "sync/settings/limitAccountPresentation", "sync/content", "nothing",
            ]  # fmt: skip
            for path in paths:
                hubs.compare(path, f"/api/{path}")
            later = {"deviceId": "studio-laptop", "updatedAt": ahead(seconds=5), "limitsOnly": True}
            hubs.send("POST", "/api/ingest", later | {"limits": limits()})
            time.sleep(0.4)
            hubs.compare("stats after limits alone", "/api/stats")
            changed = {name: laptop[name] for name in laptop if name not in ("history", "limits")}
            changed |= {"updatedAt": ahead(seconds=9), "today": period("a", 900000)}
            hubs.send("POST", "/api/ingest", changed)
            time.sleep(0.4)
            hubs.compare("stats after an update without history", "/api/stats")
            for path in ("stats", "devices", "history", "v2/summary"):
                hubs.compare(f"{path} without a secret", f"/api/{path}", secret=None)
            hubs.compare("stats with a wrong secret", "/api/stats", secret="wrong")
            hubs.compare("removing a device", "/api/devices/build-tower", "DELETE")
            hubs.compare("stats after that", "/api/stats")
            time.sleep(ROUND)
            hubs.stop()
            hubs.start()
            time.sleep(0.5)
            restarted = EXPECTED + NOT_SAVED
            hubs.compare("stats after a restart", "/api/stats", expected=restarted)
            hubs.compare("history after a restart", "/api/history")
        finally:
            hubs.stop()
    if hubs.unexpected:
        sys.exit(f"{hubs.unexpected} unexpected differences")
    print("No unexpected differences")


if __name__ == "__main__":
    main()
