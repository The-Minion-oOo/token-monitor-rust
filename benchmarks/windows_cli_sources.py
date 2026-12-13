"""Replay six local CLI sources with the pinned Windows scanner."""

import argparse
from copy import deepcopy
from datetime import datetime, timedelta
import hashlib
import json
import os
from pathlib import Path
import platform
import secrets
import stat
import subprocess
import tempfile
import time

from windows_activity import run_app
from windows_baseline import RenderEvents, port_for_run, repeat_until, roots_and_settings, send_command
from windows_database_sources import REFERENCE_FILES, REFERENCE_HEAD, SCANNER_SHA256, ticks
from windows_ide_sources import REFERENCE, compare_hub, instant, write
from windows_model_pricing import fetch, periods


CLIENTS = 'gemini,amp,droid,kimi,qwen,grok'


def gemini(home, today):
    stamp = instant(today)
    write(home / 'tmp/fixture-project/chats/session-ok.json',
          {'sessionId': 'gemini-fixture', 'projectHash': 'fixture-project', 'startTime': stamp,
           'lastUpdated': stamp, 'messages': [{'id': 'gemini-answer', 'timestamp': stamp,
             'type': 'gemini', 'model': 'gemini-2.0-flash',
             'tokens': {'input': 15, 'output': 20, 'cached': 5, 'thoughts': 2, 'total': 37}}]})


def amp_thread(name, mark, input_tokens):
    return {'id': name, 'created': ticks(mark), 'messages': [{'role': 'assistant', 'messageId': 2,
            'content': [], 'usage': {'timestamp': instant(mark), 'model': 'claude-sonnet-4-0',
            'inputTokens': input_tokens, 'outputTokens': 5,
            'cacheReadInputTokens': 0, 'cacheCreationInputTokens': 0}}]}


def amp(legacy, exports, today, prior):
    old = legacy / 'T-shared.json'
    synced = exports / 'T-shared.json'
    write(old, amp_thread('T-shared', today, 8))
    old_stamp = time.time() - 180
    os.utime(old, (old_stamp, old_stamp))
    write(synced, amp_thread('T-shared', today, 17))
    write(legacy / 'T-yesterday.json', amp_thread('T-yesterday', prior, 11))
    return synced


def droid(home, today):
    base = home / '.factory/sessions/fixture-project/droid-fixture'
    write(base.with_suffix('.settings.json'), {'model': 'claude-sonnet-4-5',
          'tokenUsage': {'inputTokens': 90, 'outputTokens': 10, 'cacheReadTokens': 20,
                         'cacheCreationTokens': 10, 'thinkingTokens': 5}})
    write(base.with_suffix('.jsonl'), [{'type': 'message', 'timestamp': instant(today),
          'message': {'role': 'assistant', 'content': 'Synthetic reply'}}], lines=True)


def kimi_work(share, today, input_tokens):
    wire = share / 'daimon/runtime/kimi-code/home/sessions/workspace/kimi-work-fixture/agents/main/wire.jsonl'
    record = {'type': 'usage.record', 'usageScope': 'turn', 'model': 'kimi-code/kimi-for-coding',
              'time': ticks(today), 'usage': {'inputOther': input_tokens, 'output': 30}}
    write(wire, [record, {**record, 'usageScope': 'session'}], lines=True)


def kimi(home, code, roaming, share, today):
    write(home / '.kimi/sessions/fixture-project/kimi-cli-fixture/wire.jsonl', [
        {'timestamp': today.timestamp(), 'message': {'type': 'StatusUpdate', 'payload': {'message_id': 'kimi-cli-turn',
          'token_usage': {'input_other': 12, 'output': 5, 'input_cache_read': 2, 'input_cache_creation': 1}}}}], lines=True)
    write(roaming / 'kimi-desktop/daimon-storage.json', {'shareDir': str(share)})
    record = {'type': 'usage.record', 'usageScope': 'turn', 'model': 'kimi-code/kimi-for-coding',
              'time': ticks(today), 'usage': {'inputOther': 100, 'output': 60}}
    write(code / 'sessions/workspace/kimi-code-fixture/agents/main/wire.jsonl',
          [record, {**record, 'usageScope': 'session'}], lines=True)
    kimi_work(share, today, 70)


def qwen(home, today):
    write(home / '.qwen/projects/fixture/chats/qwen-fixture.jsonl', [
        {'type': 'assistant', 'model': 'qwen3.5-plus', 'timestamp': instant(today), 'sessionId': 'qwen-fixture',
         'usageMetadata': {'promptTokenCount': 10000, 'candidatesTokenCount': 300, 'totalTokenCount': 10300,
                           'cachedContentTokenCount': 9000, 'thoughtsTokenCount': 120}}], lines=True)


def grok(root, today):
    write(root / 'logs/unified.jsonl', [{'ts': instant(today), 'pid': 17, 'sid': 'grok-unified-fixture',
          'msg': 'shell.turn.inference_done', 'ctx': {'loop_index': 1, 'prompt_tokens': 100,
          'cached_prompt_tokens': 60, 'completion_tokens': 25, 'reasoning_tokens': 5}}], lines=True)
    record = {'method': 'session/update', 'params': {'sessionId': 'grok-legacy-fixture',
              'update': {'sessionUpdate': 'turn_completed', 'usage': {'inputTokens': 100, 'outputTokens': 25,
                         'totalTokens': 125}}, '_meta': {'eventId': 'grok-legacy-turn', 'agentTimestampMs': ticks(today)}}}
    write(root / 'sessions/C%3A%2Ffixture%2Fproject/grok-legacy-fixture/updates.jsonl', [record], lines=True)


def reference(scanner, ref, env, date):
    run = subprocess.run([str(scanner), '--offline', '--json', '--no-spinner', '--client', CLIENTS,
                          '--group-by', 'client,model', '--since', str(date), '--until', str(date)],
                         env=env, capture_output=True, check=True, timeout=35)
    normalized = subprocess.run(['node', '-e', REFERENCE, str(ref)], input=run.stdout,
                                capture_output=True, check=True, timeout=20)
    javis = json.loads(normalized.stdout)
    javis.pop('kilo_cost')
    qwen_rows = {row['model']: {key: row[key] for key in ('input', 'output', 'cacheRead', 'cacheWrite', 'reasoning')}
                 for row in json.loads(run.stdout)['entries'] if row['client'] == 'qwen'}
    expected = deepcopy(javis['tools'])
    for model, row in qwen_rows.items():
        expected['qwen']['tokens'] += row['reasoning']
        expected['qwen']['output'] += row['reasoning']
        expected['qwen']['models'][model] += row['reasoning']
    return {'javis': javis, 'qwen_scanner_fields': qwen_rows, 'expected': expected}


def replay(root, exe, scanner, ref):
    _, env = roots_and_settings(root)
    env.pop('TOKSCALE_CONFIG_DIR')
    home, roaming, local, xdg = (Path(env[key]) for key in ('HOME', 'APPDATA', 'LOCALAPPDATA', 'XDG_DATA_HOME'))
    gemini_home, kimi_home, grok_home, work_share = (root / name for name in ('gemini override', 'kimi override', 'grok override', 'kimi work'))
    env.update(GEMINI_CLI_HOME=str(gemini_home), KIMI_CODE_HOME=str(kimi_home), GROK_HOME=str(grok_home))
    today = datetime.now().astimezone().replace(minute=0, second=0, microsecond=0)
    prior = today - timedelta(days=1)
    gemini(gemini_home, today)
    synced = amp(xdg / 'amp/threads', roaming / 'tokscale/amp-cache/threads', today, prior)
    synced.chmod(stat.S_IREAD)
    droid(home, today)
    kimi(home, kimi_home, roaming, work_share, today)
    qwen(home, today)
    grok(grok_home, today)

    ref_env = {**env, 'TOKSCALE_CONFIG_DIR': str(roaming / 'tokscale')}
    before = reference(scanner, ref, ref_env, today.date())
    before_prior = reference(scanner, ref, ref_env, prior.date())
    assert set(before['javis']['raw_clients']) == set(CLIENTS.split(',')), before
    assert before['javis']['tools']['qwen']['tokens'] == 10180 and before['expected']['qwen']['tokens'] == 10300, before
    assert before['expected']['amp']['tokens'] == 22 and before_prior['expected']['amp']['tokens'] == 16, before

    port, secret = port_for_run(), secrets.token_urlsafe(32)
    env['TOKEN_MONITOR_RUST_HUB_SECRET'] = secret
    cmd = [str(exe), '--benchmark', '--scanner', str(scanner), '--hub', '--hub-bind', f'127.0.0.1:{port}']
    private_root = local / 'TokenMonitorRust/tokscale/amp-cache/threads/.token-monitor-imported'

    def collect(process):
        events = RenderEvents(process)
        rust = {'today': compare_hub(port, secret, before['expected'], process)}
        staged = private_root / 'T-shared.json'
        assert staged.is_file() and not staged.samefile(synced), 'Expected a copied read-only export'
        assert staged.stat().st_mtime_ns == synced.stat().st_mtime_ns
        rust['amp_copy_preserved_mtime'] = True

        def history_ready():
            for day in fetch(port, secret, '/api/history').get('daily', []):
                if day['date'] == str(prior.date()) and day['tokens'] == 16:
                    return day['perClient']['amp']['tokens']
            return None

        rust['prior_day_amp'] = repeat_until(history_ready, 'prior-day Amp usage', process, timeout=40)
        send_command(process, 'search Kimi')
        events.wait(0, sessions={'matches': 3})
        rust['kimi_sessions'] = 3

        synced.chmod(stat.S_IREAD | stat.S_IWRITE)
        original_stamp = synced.stat()
        replacement = synced.with_suffix('.tmp')
        write(replacement, amp_thread('T-shared', today, 27))
        os.utime(replacement, ns=(original_stamp.st_atime_ns, original_stamp.st_mtime_ns))
        started = time.perf_counter()
        replacement.replace(synced)
        assert (synced.stat().st_size, synced.stat().st_mtime_ns) == (
            original_stamp.st_size, original_stamp.st_mtime_ns)
        original = synced.read_bytes()
        expected = deepcopy(before['expected'])
        expected['amp']['tokens'] += 10
        amp_model, = expected['amp']['models']
        expected['amp']['models'][amp_model] += 10
        rust['after_update'] = compare_hub(port, secret, expected, process)
        rust['write_to_updated_hub_ms'] = round((time.perf_counter() - started) * 1000, 1)
        after = reference(scanner, ref, ref_env, today.date())
        assert after['expected'] == rust['after_update']

        unmanaged = private_root.parent / 'T-unmanaged.json'
        write(unmanaged, amp_thread('T-unmanaged', today, 400))
        send_command(process, 'refresh')

        def stale():
            device, = fetch(port, secret, '/api/stats').get('devices', [])
            return device.get('stale')

        repeat_until(lambda: stale() or None, 'stale collection during Amp cache conflict', process)
        assert periods(port, secret)['today']['clients']['amp'] == 32
        unmanaged.unlink()
        repeat_until(lambda: True if stale() is False else None, 'collection recovered from Amp cache conflict', process)
        rust['amp_conflict_kept_previous_usage'] = True

        work_new = root / 'kimi work moved'
        kimi_work(work_new, today, 71)
        write(roaming / 'kimi-desktop/daimon-storage.json', {'shareDir': str(work_new)})
        kimi_model = 'kimi-for-coding'
        expected['kimi']['tokens'] += 1
        expected['kimi']['models'][kimi_model] += 1
        compare_hub(port, secret, expected, process)

        kimi_work(work_new, today, 72)
        expected['kimi']['tokens'] += 1
        expected['kimi']['models'][kimi_model] += 1
        rust['kimi_work_after_relocation'] = compare_hub(port, secret, expected, process)['kimi']['tokens']

        send_command(process, 'quit')
        process.wait(timeout=15)
        assert not private_root.exists() and synced.read_bytes() == original
        rust['preserved_original_amp_export'] = True
        return {'rust': rust, 'reference_today': before, 'reference_prior': before_prior, 'reference_after_update': after}

    return run_app(root, env, cmd, collect, True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--exe', type=Path, default=Path('target/release/token-monitor-rust.exe'))
    parser.add_argument('--scanner', type=Path, required=True)
    parser.add_argument('--reference', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    exe, scanner, ref = (path.resolve(strict=True) for path in (args.exe, args.scanner, args.reference))
    sha = hashlib.sha256(scanner.read_bytes()).hexdigest()
    assert sha == SCANNER_SHA256
    path = 'src/shared/history.js'
    source = (ref / path).read_bytes()
    blob = hashlib.sha1(f'blob {len(source)}\0'.encode('ascii') + source).hexdigest()
    assert blob == REFERENCE_FILES[path]
    with tempfile.TemporaryDirectory(prefix='tm-cli-sources-') as directory:
        result = replay(Path(directory), exe, scanner, ref)
    result['build'] = {'rust_exe_sha256': hashlib.sha256(exe.read_bytes()).hexdigest(), 'scanner_sha256': sha,
                       'reference_commit': REFERENCE_HEAD, 'reference_history_blob': blob,
                       'windows': platform.version(), 'live_update_samples': 1}
    args.output.write_text(json.dumps(result, indent=2) + '\n', encoding='utf-8')


if __name__ == '__main__':
    main()
