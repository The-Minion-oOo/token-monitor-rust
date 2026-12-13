"""Replay six more CLI usage sources against the pinned Windows scanner."""

import argparse
from copy import deepcopy
from datetime import datetime, timedelta
import hashlib
import json
from pathlib import Path
import platform
import secrets
import subprocess
import tempfile
import time

from windows_activity import run_app
from windows_baseline import port_for_run, roots_and_settings, send_command
from windows_database_sources import REFERENCE_FILES, REFERENCE_HEAD, SCANNER_SHA256, ticks
from windows_ide_sources import REFERENCE, compare_hub, instant, write
from windows_model_pricing import periods

CLIENTS = 'mcode,vibe,prime-agent,jcode,junie,opencodereview'
FIELDS = ('input', 'output', 'cacheRead', 'cacheWrite', 'reasoning')


def minimax(root, mark):
    folder = root / 'v2/sessions' / mark.strftime('%Y/%m/%d') / '12-10-30-000-session_MiniMaxFixture'
    write(folder / 'manifest.json', {'schemaVersion': 1, 'sessionId': 'minimax-fixture',
                                     'createdAtMs': ticks(mark)})
    records = []
    for key, usage in (
        ('reply-separate', {'input': 40, 'output': 12, 'cacheRead': 6, 'cacheWrite': 2,
                           'reasoning': 3, 'totalTokens': 63}),
        ('reply-included', {'input': 10, 'output': 3, 'reasoning': 2, 'totalTokens': 13}),
    ):
        records.append({'message_id': key, 'turn_id': key,
                        'message': {'role': 'assistant', 'model': 'MiniMax-M2.5', 'provider': 'minimax',
                                    'timestamp': ticks(mark), 'usage': usage}})
    write(folder / 'messages.jsonl', records, lines=True)


def vibe(root, mark):
    write(root / 'logs/session/fixture/meta.json', {
        'session_id': 'vibe-fixture', 'start_time': instant(mark), 'title': 'Vibe sample',
        'origin_directory': 'C:/fixture/project', 'config': {'active_model': 'codestral-latest'},
        'stats': {'steps': 1, 'session_prompt_tokens': 20, 'session_completion_tokens': 8,
                  'session_cached_tokens': 5},
    })


def prime_session(sessions, mark, amount):
    write(sessions / 'prime-fixture.jsonl', [
        {'type': 'session', 'version': 3, 'id': 'prime-fixture', 'cwd': 'C:/fixture/project'},
        {'type': 'message', 'id': 'prime-reply', 'timestamp': instant(mark),
         'message': {'role': 'assistant', 'provider': 'anthropic', 'model': 'claude-opus-5',
                     'usage': {'input': amount, 'output': 5, 'cacheRead': 8, 'cacheWrite': 1}}},
    ], lines=True)


def jcode_reply(mark, amount):
    return {'id': 'jcode-reply', 'role': 'assistant', 'timestamp': instant(mark),
            'token_usage': {'input_tokens': amount, 'output_tokens': 8, 'cache_read_input_tokens': 5,
                            'cache_creation_input_tokens': 2, 'reasoning_output_tokens': 3}}


def jcode(root, mark):
    folder = root / 'sessions'
    write(folder / 'session_fixture.json',
          {'id': 'session_fixture', 'provider_key': 'anthropic', 'model': 'claude-opus-5',
           'working_dir': 'C:/fixture/project', 'messages': [jcode_reply(mark, 20)]})
    return folder / 'session_fixture.journal.jsonl'


def junie(home, mark):
    def row(model, prompt, output, **pricing):
        return {'model': model, 'inputTokens': prompt, 'outputTokens': output, **pricing}

    event = {'timestampMs': ticks(mark), 'event': {'agentEvent': {'kind': 'LlmResponseMetadataEvent',
             'modelUsage': [row('junie-local-fixture', 19, 9, cost=0),
                            row('junie-unpriced-fixture', 7, 2)]}}}
    write(home / '.junie/sessions/project/junie-fixture/events.jsonl', [event, event], lines=True)


def review(home, mark):
    write(home / '.opencodereview/sessions/review/fixture.jsonl',
          [{'type': 'llm_response', 'sessionId': 'review-fixture', 'timestamp': instant(mark),
            'model': 'gpt-4o', 'usage': {'prompt_tokens': 10, 'completion_tokens': 2,
                                         'cache_read_tokens': 3, 'cache_write_tokens': 1}}], lines=True)


def reference(scanner, ref, env, mark, root):
    date = str(mark.date())
    scan = subprocess.run([str(scanner), '--offline', '--json', '--no-spinner', '--client', CLIENTS,
                           '--group-by', 'client,model', '--since', date, '--until', date],
                          env=env, cwd=root, capture_output=True, check=True, timeout=35)
    converted = subprocess.run(['node', '-e', REFERENCE, str(ref)], input=scan.stdout,
                               capture_output=True, check=True, timeout=25)
    javis = json.loads(converted.stdout)
    javis.pop('kilo_cost')
    expected = deepcopy(javis['tools'])
    rows = []
    for row in json.loads(scan.stdout)['entries']:
        rows.append({key: row[key] for key in ('client', 'model', 'cost', *FIELDS)})
        if row['client'] == 'mcode':
            expected['mcode']['tokens'] += row['reasoning']
            expected['mcode']['output'] += row['reasoning']
            expected['mcode']['models'][row['model']] += row['reasoning']
    return {'javis': javis, 'expected': expected, 'scanner_rows': rows}


def replay(root, exe, scanner, ref):
    _, env = roots_and_settings(root)
    home = Path(env['HOME'])
    mark = datetime.now().astimezone().replace(minute=15, second=0, microsecond=0)
    minimax_home, vibe_home, prime_home, prime_sessions, jcode_home = (
        root / name for name in ('MiniMax store', 'Vibe override', 'Prime agent', 'Prime session store', 'Jcode override'))
    env.update(MINIMAX_DATA_DIR=str(minimax_home), VIBE_HOME=str(vibe_home),
               PRIME_AGENT_CODING_AGENT_DIR=str(prime_home), JCODE_HOME=str(jcode_home))
    minimax(minimax_home, mark)
    vibe(vibe_home, mark)
    prime_session(prime_sessions, mark, 13)
    write(prime_home / 'settings.json', {'sessionDir': str(prime_sessions)})
    journal = jcode(jcode_home, mark)
    junie(home, mark)
    review(home, mark)
    before = reference(scanner, ref, env, mark, root)
    assert set(before['javis']['raw_clients']) == set(CLIENTS.split(',')), before
    assert before['javis']['tools']['mcode']['tokens'] == 73, before
    assert before['expected']['mcode']['tokens'] == 76, before
    assert before['expected']['junie']['tokens'] == 37, before

    port, secret = port_for_run(), secrets.token_urlsafe(32)
    env['TOKEN_MONITOR_RUST_HUB_SECRET'] = secret
    cmd = [str(exe), '--benchmark', '--scanner', str(scanner), '--hub', '--hub-bind', f'127.0.0.1:{port}']

    def collect(process):
        result = {'usage': compare_hub(port, secret, before['expected'], process)}
        today = periods(port, secret)['today']
        unpriced = today['clientUnpricedTokens'].get('junie', 0)
        assert unpriced == 9 and today['clientCosts'].get('junie', 0) == 0, today
        result['junie_pricing'] = {'priced_at_zero_tokens': 28, 'unpriced_tokens': unpriced}

        expected = deepcopy(before['expected'])
        updated = expected['jcode']
        updated['tokens'] += 7
        updated['models']['claude-opus-5'] += 7
        started = time.perf_counter()
        write(journal, [{'append_messages': [jcode_reply(mark + timedelta(seconds=2), 27)]}], lines=True)
        result['after_update'] = compare_hub(port, secret, expected, process)
        result['write_to_updated_hub_ms'] = round((time.perf_counter() - started) * 1000, 1)
        after = reference(scanner, ref, env, mark, root)
        assert after['expected'] == result['after_update']

        moved = root / 'Moved Prime store' / 'sessions'
        prime_session(moved, mark, 15)
        write(prime_home / 'settings.json', {'sessionDir': str(moved)})
        prime = expected['prime-agent']
        prime['tokens'] += 2
        prime['models']['claude-opus-5'] += 2
        result['prime_relocated_tokens'] = compare_hub(port, secret, expected, process)['prime-agent']['tokens']
        prime_session(moved, mark, 17)
        prime['tokens'] += 2
        prime['models']['claude-opus-5'] += 2
        moved_usage = compare_hub(port, secret, expected, process)
        result['prime_updated_tokens'] = moved_usage['prime-agent']['tokens']
        final = reference(scanner, ref, env, mark, root)
        assert final['expected'] == moved_usage
        send_command(process, 'quit')
        process.wait(timeout=15)
        return {'rust': result, 'reference': before, 'reference_after_update': after,
                'reference_after_prime_relocation': final}

    return run_app(root, env, cmd, collect, True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--exe', type=Path, default=Path('target/release/token-monitor-rust.exe'))
    parser.add_argument('--scanner', type=Path, required=True)
    parser.add_argument('--reference', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    exe, scanner, ref = (path.resolve(strict=True) for path in (args.exe, args.scanner, args.reference))
    scanner_hash = hashlib.sha256(scanner.read_bytes()).hexdigest()
    assert scanner_hash == SCANNER_SHA256
    relative = 'src/shared/history.js'
    source = (ref / relative).read_bytes()
    blob = hashlib.sha1(f'blob {len(source)}\0'.encode('ascii') + source).hexdigest()
    assert blob == REFERENCE_FILES[relative]
    with tempfile.TemporaryDirectory(prefix='tm-extra-cli-sources-') as directory:
        result = replay(Path(directory), exe, scanner, ref)
    result['build'] = {'rust_exe_sha256': hashlib.sha256(exe.read_bytes()).hexdigest(),
                       'scanner_sha256': scanner_hash, 'reference_commit': REFERENCE_HEAD,
                       'reference_history_blob': blob, 'windows': platform.version(), 'live_update_samples': 1}
    args.output.write_text(json.dumps(result, indent=2) + '\n', encoding='utf-8')


if __name__ == '__main__':
    main()
