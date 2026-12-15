"""Replay mirrored files and an exported SQLite database in a disposable WSL distro."""

import argparse
from concurrent.futures import ThreadPoolExecutor
from contextlib import contextmanager
from datetime import datetime, timedelta
import hashlib
import json
import os
from pathlib import Path
import platform
from queue import Empty
import re
import secrets
import shutil
import subprocess
import tempfile
import time
import uuid

from windows_activity import run_app
from windows_agent_sessions import simple, usage
from windows_baseline import (
    RenderEvents, codex_turn, iso, json_lines, port_for_run, repeat_until, roots_and_settings,
    send_command, write_fixture,
)
from windows_cli_sources import amp_thread, droid, gemini, grok, qwen
from windows_database_sources import SCANNER_SHA256, write_hermes
from windows_extra_cli_sources import jcode, junie
from windows_ide_sources import copilot_otel, extension_task, write
from windows_model_pricing import fetch, periods
from windows_session_details import usage_rows


REFERENCE = """
const fs = require('node:fs');
const path = require('node:path');
const cp = require('node:child_process');
const [ref, scanner, distribution, clients] = process.argv.slice(1);
const { collectWslUsage } = require(path.join(ref, 'src/shared/wslUsage.js'));
const { extractUsageFromTokscale, mergePeriods } = require(path.join(ref, 'src/shared/usage.js'));
const scannerEnv = JSON.parse(fs.readFileSync(0, 'utf8'));
const scannerFailures = [];
const timeout = clients === 'hermes' && distribution ? 45000 : 15000;
function run({ clients, flags }) {
    try {
        return JSON.parse(cp.execFileSync(scanner,
            ['--offline', '--json', '--no-spinner', '--group-by', 'client,model', '--client', clients, ...flags],
            { env: scannerEnv, windowsHide: true, timeout }
        ));
    } catch (error) {
        scannerFailures.push({
            timedOut: error.code === 'ETIMEDOUT',
            exitCode: Number.isInteger(error.status) ? error.status : null
        });
        throw error;
    }
}
(async () => {
    const native = extractUsageFromTokscale(run({ clients, flags: ['--today'] }));
    if (!distribution) {
        console.log(JSON.stringify({ windows: native.totalTokens, clients: native.clients }));
        return;
    }
    let scanFailures = 0;
    const { bundle, detected } = await collectWslUsage({
        clients, allTimeSince: '2020-01-01', runTokscale: run, logger() { scanFailures += 1; }
    }, {
        platform: 'win32',
        exec(cmd, args) {
            if (cmd === 'reg') return Buffer.from('test fixture');
            if (cmd !== 'wsl.exe' || !args.includes('--running')) throw Error('Unexpected inventory command');
            return Buffer.from(distribution);
        }
    });
    console.log(JSON.stringify({
        windows: native.totalTokens, wsl: bundle.today.totalTokens,
        merged: mergePeriods(native, bundle.today).totalTokens, clients: bundle.today.clients,
        ...(clients === 'hermes' ? { detected, scanFailures, scannerFailures, timeoutSeconds: timeout / 1000 } : {})
    }));
})().catch(error => { console.error(error); process.exitCode = 1; });
"""


def scanner_hash(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def running():
    result = subprocess.run(['wsl.exe', '--list', '--running', '--quiet'],
                            capture_output=True, check=True, timeout=10)
    output = result.stdout
    return [line.strip('\ufeff \r') for line in
            output.decode('utf-16-le' if b'\x00' in output else 'utf-8-sig').splitlines()]


def observe_stopped(distro, *, already_stopped=False, action=None):
    start = time.monotonic()
    samples = []
    consecutive_absent = 0
    confirmed = already_stopped
    reappeared = False
    while time.monotonic() - start < 5 or (action is not None and not action.done()):
        names = running()
        if set(names) - {distro}:
            raise RuntimeError('An unrelated distribution started during the replay')
        present = distro in names
        consecutive_absent = 0 if present else consecutive_absent + 1
        reappeared |= confirmed and present
        confirmed |= consecutive_absent >= 3
        samples.append({'elapsed_ms': round((time.monotonic() - start) * 1000), 'running': present})
        time.sleep(0.2)
    return {'confirmed_stopped': confirmed, 'reappeared': reappeared, 'samples': samples}


def require_stopped(observation):
    if not observation['confirmed_stopped'] or observation['reappeared'] or observation['samples'][-1]['running']:
        raise RuntimeError(f'Fixture stop was not stable: {observation}')


def open_live_session(process, events, session):
    mark = time.perf_counter()
    send_command(process, f'open-session {session}')
    deadline = mark + 30
    while time.perf_counter() < deadline:
        try:
            item = events.events.get(timeout=max(0, deadline - time.perf_counter()))
        except Empty:
            break
        if isinstance(item, Exception):
            raise item
        received, event = item
        if received < mark or event['event'] != 'turns' or not event['complete']:
            continue
        rows = usage_rows(event['rows'])
        if rows == [[100, 40, 0, 0, 0]] * 3:
            return sum(sum(row) for row in rows)
    raise TimeoutError('Rust did not show all three generated WSL turns')


def write_codex(home, stamp, seed, count):
    session = str(uuid.uuid5(uuid.NAMESPACE_URL, 'token-monitor/wsl/' + seed))
    path = (home / '.codex/sessions' / stamp.strftime('%Y/%m/%d') /
            f'rollout-{stamp:%Y-%m-%dT%H-%M-%S}-{session}.jsonl')
    work = '/root/generated/wsl-project'
    header = {'id': session, 'timestamp': iso(stamp), 'cwd': work, 'originator': 'codex_cli_rs'}
    json_lines(path, [
        {'timestamp': iso(stamp), 'type': 'session_meta', 'payload': header},
        {'timestamp': iso(stamp), 'type': 'turn_context', 'payload': {'model': 'gpt-5.4', 'cwd': work}},
        *(codex_turn(stamp, turn) for turn in range(1, count + 1)),
    ])
    return path, session


def host_compare(exe, scanner, env, root, expected, check):
    port, secret = port_for_run(), secrets.token_urlsafe(32)
    env = dict(env, TOKEN_MONITOR_RUST_HUB_SECRET=secret)
    command = [str(exe), '--benchmark', '--scanner', str(scanner), '--hub',
               '--hub-bind', f'127.0.0.1:{port}']

    def collect(process):
        events = RenderEvents(process)

        def ready(total):
            snapshot = {}

            def read():
                nonlocal snapshot
                snapshot = periods(port, secret).get('today', {})
                return snapshot if snapshot.get('totalTokens') == total else None

            try:
                return repeat_until(read, f'Today usage {total}', process, timeout=45)
            except TimeoutError as error:
                raise TimeoutError(
                    f"{root.name}: expected {total} tokens, received {snapshot.get('totalTokens')} "
                    f"with clients {snapshot.get('clients')}"
                ) from error
        first = ready(expected)
        evidence = check(process, events, ready, port, secret)
        send_command(process, 'quit')
        if process.wait(timeout=20) != 0:
            raise RuntimeError('Rust did not close cleanly')
        return {'today': first['totalTokens'], 'clients': first.get('clients'), **evidence}

    result = run_app(root, env, command, collect, True)
    assert not list((Path(env['TOKSCALE_CONFIG_DIR']) / 'wsl-staging').rglob('state.db'))
    return result


def fixture_name(receipt):
    distro = receipt.read_text(encoding='utf-8').strip()
    if not re.fullmatch(r'TokenMonitor-Test-[a-f0-9]{12}', distro):
        raise ValueError('The receipt must identify a generated Token Monitor fixture distribution')
    return distro


def reference_report(args, env, distro, clients):
    command = ['node', '-e', REFERENCE, str(args.reference), str(args.scanner), distro, clients]
    timeout = 165 if clients == 'hermes' and distro else 65
    return json.loads(subprocess.run(command, input=json.dumps(env), text=True,
                                     capture_output=True, check=True, timeout=timeout).stdout)


@contextmanager
def start_fixture(distro):
    command = ['wsl.exe', '--distribution', distro, '--exec', '/bin/sleep', '300']
    with subprocess.Popen(command, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL) as keepalive:
        try:
            repeat_until(lambda: distro if running() == [distro] else None,
                         'fixture WSL startup', keepalive, timeout=15)
            yield keepalive
        finally:
            if distro in running():
                subprocess.run(['wsl.exe', '--terminate', distro],
                               capture_output=True, check=True, timeout=15)
            if keepalive.poll() is None:
                keepalive.terminate()


def stopped_profile(args, root):
    if running():
        raise RuntimeError('No distribution should be running at the start of a stopped test')
    _, env = roots_and_settings(root)
    write_fixture(root, 'small')
    config = root / 'usage/collection.json'
    config.parent.mkdir(parents=True)
    config.write_text(json.dumps({'scan_wsl': True}), encoding='utf-8')
    result = host_compare(args.exe, args.scanner, env, root, 350,
                          lambda *_: {'any_running_after_first_report': bool(running())})
    result['any_running_after_exit'] = bool(running())
    return result


def replay(args, root, distro, keepalive):
    if running() != [distro]:
        raise RuntimeError('Start only the disposable fixture distribution for this replay')
    home = Path(rf'\\wsl$\{distro}\root')
    if any((home / path).exists() for path in (
        '.codex', '.claude', '.local/share/token-monitor-rust/sqlite-export',
    )):
        raise RuntimeError('Use an empty fixture home')

    _, env = roots_and_settings(root)
    codex, claude, _, tokens = write_fixture(root, 'small')
    assert tokens == 350
    for path in (codex, claude):
        destination = home / path.relative_to(root / 'home')
        destination.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(path, destination)
    now = datetime.now().astimezone()
    mark = max(now.replace(hour=0, minute=0, second=0, microsecond=0), now - timedelta(minutes=3))
    active, session = write_codex(home, mark, 'today', 2)
    yesterday = mark - timedelta(days=1)
    write_codex(home, yesterday, 'yesterday', 1)
    local_db = root / 'hermes-closed.db'
    write_hermes(local_db, mark)

    reference = reference_report(args, env, distro, 'codex,claude')
    assert reference == {'windows': 350, 'wsl': 630, 'merged': 980,
                         'clients': {'codex': 420, 'claude': 210}}, reference
    off = host_compare(args.exe, args.scanner, env, root, 350, lambda *_: {})

    config = Path(env['TOKSCALE_CONFIG_DIR']).with_name('usage') / 'collection.json'
    config.parent.mkdir(exist_ok=True)
    config.write_text(json.dumps({'scan_wsl': True}), encoding='utf-8')

    def enabled(process, events, ready, port, secret):
        def history():
            for row in fetch(port, secret, '/api/history').get('daily', []):
                if row['date'] == str(yesterday.date()) and row['tokens'] == 140:
                    return row['tokens']
            return None
        prior = repeat_until(history, 'WSL yesterday usage', process, timeout=30)

        export = home / '.local/share/token-monitor-rust/sqlite-export/hermes/state.db'
        export.parent.mkdir(parents=True)
        publishing = export.with_suffix('.tmp')
        shutil.copyfile(local_db, publishing)
        os.replace(publishing, export)
        start = time.perf_counter()
        send_command(process, 'refresh')
        after_export = ready(2280)
        elapsed = round((time.perf_counter() - start) * 1000, 1)
        assert after_export['clients'].get('hermes') == 1650

        json_lines(active, [codex_turn(mark, 3)], mode='a')
        start = time.perf_counter()
        send_command(process, 'refresh')
        updated = ready(2420)
        refresh = round((time.perf_counter() - start) * 1000, 1)
        assert updated['clients'].get('codex') == 560
        turn_tokens = open_live_session(process, events, session)

        # Leave the cached index in place and clear its selected transcript.
        stamp = time.perf_counter()
        send_command(process, f'search {session}')
        events.wait(stamp, sessions={'matches': 1})
        subprocess.run(['wsl.exe', '--terminate', distro], capture_output=True, check=True, timeout=15)
        keepalive.wait(timeout=15)
        before_open = observe_stopped(distro)
        require_stopped(before_open)

        def open_and_refresh():
            stamp = time.perf_counter()
            send_command(process, f'open-session {session}')
            events.wait(stamp, turnsstopped={})
            send_command(process, 'refresh')
            return ready(350)

        with ThreadPoolExecutor(max_workers=1) as executor:
            action = executor.submit(open_and_refresh)
            through_refresh = observe_stopped(distro, already_stopped=True, action=action)
            require_stopped(through_refresh)
            windows_only = action.result()
        return {'yesterday': prior, 'hermes_after_export': 1650,
                'export_refresh_ms': elapsed, 'today_after_update': updated['totalTokens'],
                'file_refresh_ms': refresh, 'live_turn_tokens': turn_tokens,
                'cached_turn_state': 'distribution stopped',
                'windows_only_after_refresh': windows_only['totalTokens'],
                'before_cached_open': before_open, 'through_refresh': through_refresh}

    on = host_compare(args.exe, args.scanner, env, root, 630, enabled)
    after_exit = observe_stopped(distro, already_stopped=True)
    require_stopped(after_exit)
    followup = stopped_profile(args, root / 'stopped-after-live')
    assert not followup['any_running_after_first_report'] and not followup['any_running_after_exit']
    return {'reference': reference, 'disabled': off, 'enabled': on,
            'after_live': {'after_exit': after_exit, 'fresh_app': followup}}


def extended_replay(args, root, distro):
    home = Path(rf'\\wsl$\{distro}\home\fixture')
    if home.exists():
        raise RuntimeError('Use a fresh fixture distribution')
    mark = datetime.now().astimezone()
    gemini(home / '.gemini', mark)
    qwen(home, mark)
    droid(home, mark)
    grok(home / '.grok', mark)
    jcode(home / '.jcode', mark)
    junie(home, mark)

    legacy = home / '.grok/sessions'
    unified = home / '.grok/logs/unified.jsonl'
    hidden_legacy, hidden_unified = home / 'inactive-legacy', home / 'inactive-unified'
    expected = {'gemini': 37, 'qwen': 10300, 'droid': 135, 'grok': 250, 'jcode': 38, 'junie': 37}
    comparisons = {}
    for mode in ('both', 'legacy', 'unified'):
        if mode == 'legacy':
            unified.rename(hidden_unified)
        if mode == 'unified':
            hidden_unified.rename(unified)
            legacy.rename(hidden_legacy)
        folder = root / mode
        _, env = roots_and_settings(folder)
        config = folder / 'usage/collection.json'
        config.parent.mkdir()
        config.write_text(json.dumps({'scan_wsl': True}), encoding='utf-8')
        rust_expected = {**expected, 'grok': 250 if mode == 'both' else 125}
        # The reference excludes the 120 reasoning tokens in the generated Qwen row.
        javis_expected = {**rust_expected, 'qwen': 10180}
        reference = reference_report(args, env, distro, ','.join(expected))
        assert reference['windows'] == 0 and reference['clients'] == javis_expected, reference
        result = host_compare(args.exe, args.scanner, env, folder, sum(rust_expected.values()), lambda *_: {})
        assert {tool: tokens for tool, tokens in result['clients'].items() if tokens} == rust_expected, result
        comparisons[mode] = {'reference': reference, 'rust': result}
    return comparisons


def workspace_replay(args, root, distro):
    home = Path(rf'\\wsl$\{distro}\home\fixture')
    if home.exists():
        raise RuntimeError('Use a fresh fixture distribution')
    mark = datetime.now().astimezone()
    write(home / '.local/share/amp/threads/T-wsl-fixture.json', amp_thread('T-wsl-fixture', mark, 12))
    copilot_otel(home, mark)

    for index, (project, amount) in enumerate((
        ('.config/Code/User', 110),
        ('.vscode-server/data/User', 61),
    )):
        tasks = home / project / 'globalStorage/kilocode.kilo-code/tasks'
        extension_task(tasks, f'kilo-wsl-{index}', mark, (amount, 7, 3, 1, 0.1))

    nested = home / '.omo/agent/projects/fixture-project'
    for name, parent, counts in (
        ('direct', home / '.omo/senpi-task/children', usage(22, 5)),
        ('project', nested / 'senpi-task/children', usage(14, 8)),
        ('excluded', nested / 'unrelated', usage(999, 4)),
    ):
        source = parent / name / 'sessions' / f'{name}.jsonl'
        write(source, simple(mark, name, '/home/fixture/project', counts), lines=True)

    _, env = roots_and_settings(root)
    config = root / 'usage/collection.json'
    config.parent.mkdir()
    config.write_text(json.dumps({'scan_wsl': True}), encoding='utf-8')
    expected = {'amp': 17, 'copilot': 49, 'kilo': 185, 'senpi': 49}
    reference = reference_report(args, env, distro, 'amp,copilot,kilocode,senpi')
    assert reference['windows'] == 0 and reference['clients'] == expected, reference
    rust = host_compare(args.exe, args.scanner, env, root, sum(expected.values()), lambda *_: {})
    assert {tool: tokens for tool, tokens in rust['clients'].items() if tokens} == expected, rust
    return {'reference': reference, 'rust': rust}


def restart_replay(args, root, distro, source, expected, prepare):
    def collect(name, enabled, total, check=lambda *_: {}):
        folder = root / name
        _, env = roots_and_settings(folder)
        write_fixture(folder, 'small')
        config = folder / 'usage/collection.json'
        config.parent.mkdir()
        config.write_text(json.dumps({'scan_wsl': enabled}), encoding='utf-8')
        return host_compare(args.exe, args.scanner, env, folder, total, check)

    def after_stop(process, _events, ready, _port, _secret):
        subprocess.run(['wsl.exe', '--terminate', distro], capture_output=True, check=True, timeout=15)
        require_stopped(observe_stopped(distro))
        def refresh():
            send_command(process, 'refresh')
            return ready(350)

        with ThreadPoolExecutor(max_workers=1) as executor:
            action = executor.submit(refresh)
            observation = observe_stopped(distro, already_stopped=True, action=action)
            require_stopped(observation)
            refreshed = action.result()
        return {'after_stop': refreshed['totalTokens'], 'stayed_stopped': True}

    with start_fixture(distro):
        comparison = prepare()
        disabled = collect('disabled', False, 350)
        enabled = collect('enabled', True, 350 + expected, after_stop)
    with start_fixture(distro):
        restarted = collect('restarted', True, 350 + expected)
    assert source not in disabled['clients'] or disabled['clients'][source] == 0
    assert enabled['clients'][source] == restarted['clients'][source] == expected
    return {**comparison, 'disabled': disabled, 'enabled': enabled, 'restarted': restarted}


def minimax_replay(args, root, distro):
    now = datetime.now().astimezone()
    home = Path(rf'\\wsl$\{distro}\home\fixture')
    store = home / '.mavis-fixture/v2/sessions' / f'{now:%Y/%m/%d}' / 'fixture'

    def prepare():
        store.mkdir(parents=True)
        (store / 'manifest.json').write_text('{"sessionId":"mvs_fixture"}', encoding='utf-8')
        row = {'message_id': 'first', 'turn_id': 'fixture:turn', 'message': {
            'role': 'assistant', 'model': 'MiniMax-M2.5', 'provider': 'minimax',
            'timestamp': str(int(now.timestamp() * 1000)),
            'usage': {'input': 40, 'output': 12, 'reasoning': 3, 'cache': {'read': '6', 'write': 2},
                      'totalTokens': 63},
        }}
        json_lines(store / 'snapshots/001.jsonl', [row])
        json_lines(store / 'messages.jsonl', [row])
        _, env = roots_and_settings(root / 'reference')
        reference = reference_report(args, env, distro, 'mcode')
        assert reference['clients'] == {'mcode': 60}, reference
        return {'reference': reference}

    return restart_replay(args, root, distro, 'mcode', 63, prepare)


def hermes_database_replay(args, root, distro):
    home = Path(rf'\\wsl$\{distro}\home\fixture')

    def prepare():
        if not home.is_dir():
            raise RuntimeError('Create the fixture user in the disposable distribution before the replay')
        database = root / 'hermes-control/state.db'
        write_hermes(database, datetime.now().astimezone())
        stock = home / '.hermes/state.db'
        export = home / '.local/share/token-monitor-rust/sqlite-export/hermes/state.db'
        for copy in (stock, export):
            copy.parent.mkdir(parents=True)
            shutil.copyfile(database, copy)
            assert scanner_hash(copy) == scanner_hash(database)

        _, env = roots_and_settings(root / 'reference')
        direct = reference_report(args, {**env, 'HERMES_HOME': str(database.parent)}, '', 'hermes')
        assert direct == {'windows': 1650, 'clients': {'hermes': 1650}}, direct
        reference = reference_report(args, env, distro, 'hermes')
        assert reference['windows'] == 0 and reference['merged'] == reference['wsl'], reference
        assert 'hermes' in reference['detected'], reference
        status = 'scan failed'
        if reference['scanFailures'] == 0:
            assert reference['clients'].get('hermes', 0) == reference['wsl'] in (0, 1650), reference
            status = 'matched' if reference['wsl'] == 1650 else 'no usage returned'
        return {'reference': reference, 'reference_status': status, 'local_control': direct,
                'database_sha256': scanner_hash(database)}

    return restart_replay(args, root, distro, 'hermes', 1650, prepare)



def main():
    parser = argparse.ArgumentParser(description=__doc__)
    if not __debug__:
        parser.error("Run with Python assertions enabled to verify the fixture results")
    parser.add_argument('--exe', type=Path, required=True)
    parser.add_argument('--scanner', type=Path, required=True)
    parser.add_argument('--reference', type=Path, required=True)
    parser.add_argument('--receipt', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True)
    modes = parser.add_mutually_exclusive_group()
    modes.add_argument('--extended', action='store_true', help='Replay six sources in a non-root home')
    modes.add_argument('--workspace-tools', action='store_true', help='Replay WSL workspace and CLI files')
    modes.add_argument('--minimax', action='store_true', help='Replay a MiniMax Code store with the v0.109.0 adapter')
    modes.add_argument('--hermes-database', action='store_true', help='Compare a closed Hermes database after WSL restart')
    args = parser.parse_args()
    args.exe = args.exe.resolve()
    args.scanner = args.scanner.resolve()
    args.reference = args.reference.resolve()
    assert scanner_hash(args.scanner) == SCANNER_SHA256
    distro = fixture_name(args.receipt)
    if running():
        raise RuntimeError('Start this replay with all distributions stopped')
    with tempfile.TemporaryDirectory(prefix='token-monitor-wsl-replay-') as directory:
        root = Path(directory)
        if args.extended:
            with start_fixture(distro):
                data = {'extended': extended_replay(args, root, distro)}
        elif args.workspace_tools:
            with start_fixture(distro):
                data = {'workspace': workspace_replay(args, root, distro)}
        elif args.minimax:
            data = {'minimax': minimax_replay(args, root, distro)}
        elif args.hermes_database:
            data = {'hermes': hermes_database_replay(args, root, distro)}
        else:
            stopped = stopped_profile(args, root / 'stopped-before-live')
            assert not stopped['any_running_after_first_report'] and not stopped['any_running_after_exit']
            with start_fixture(distro) as keepalive:
                data = replay(args, root, distro, keepalive)
            data['stopped_before_live'] = stopped
    data['app_exe_sha256'] = scanner_hash(args.exe)
    data['scanner_sha256'] = SCANNER_SHA256
    data['windows_build'] = platform.version()
    args.output.write_text(json.dumps(data, indent=2) + '\n', encoding='utf-8')
    print(json.dumps(data, indent=2))


if __name__ == '__main__':
    main()
