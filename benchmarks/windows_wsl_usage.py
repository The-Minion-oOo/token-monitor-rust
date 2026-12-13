"""Replay mirrored files and an exported SQLite database in a disposable WSL distro."""

import argparse
from datetime import datetime, timedelta
import hashlib
import json
import os
from pathlib import Path
import platform
import re
import secrets
import shutil
import subprocess
import tempfile
import time
import uuid

from windows_activity import run_app
from windows_baseline import (
    RenderEvents, codex_turn, iso, json_lines, port_for_run, repeat_until, roots_and_settings,
    send_command, write_fixture,
)
from windows_database_sources import SCANNER_SHA256, write_hermes
from windows_model_pricing import fetch, periods


REFERENCE = """
const fs = require('node:fs');
const path = require('node:path');
const cp = require('node:child_process');
const [ref, scanner, distribution] = process.argv.slice(1);
const { collectWslUsage } = require(path.join(ref, 'src/shared/wslUsage.js'));
const { extractUsageFromTokscale, mergePeriods } = require(path.join(ref, 'src/shared/usage.js'));
const scannerEnv = JSON.parse(fs.readFileSync(0, 'utf8'));
function run({ clients, flags }) {
    return JSON.parse(cp.execFileSync(scanner,
        ['--offline', '--json', '--no-spinner', '--client', clients, ...flags],
        { env: scannerEnv, windowsHide: true, timeout: 15000 }
    ));
}
(async () => {
    const clients = 'codex,claude';
    const native = extractUsageFromTokscale(run({ clients, flags: ['--today'] }));
    const { bundle } = await collectWslUsage({ clients, allTimeSince: '2020-01-01', runTokscale: run }, {
        platform: 'win32',
        exec(cmd, args) {
            if (cmd === 'reg') return Buffer.from('test fixture');
            if (cmd !== 'wsl.exe' || !args.includes('--running')) throw Error('Unexpected inventory command');
            return Buffer.from(distribution);
        }
    });
    console.log(JSON.stringify({
        windows: native.totalTokens, wsl: bundle.today.totalTokens,
        merged: mergePeriods(native, bundle.today).totalTokens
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
    return path


def host_compare(exe, scanner, env, root, expected, check):
    port, secret = port_for_run(), secrets.token_urlsafe(32)
    env = dict(env, TOKEN_MONITOR_RUST_HUB_SECRET=secret)
    command = [str(exe), '--benchmark', '--scanner', str(scanner), '--hub',
               '--hub-bind', f'127.0.0.1:{port}']

    def collect(process):
        RenderEvents(process)
        def ready(total):
            def read():
                snapshot = periods(port, secret).get('today', {})
                return snapshot if snapshot.get('totalTokens') == total else None
            return repeat_until(read, f'Today usage {total}', process, timeout=45)
        first = ready(expected)
        evidence = check(process, ready, port, secret)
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
    active = write_codex(home, mark, 'today', 2)
    yesterday = mark - timedelta(days=1)
    write_codex(home, yesterday, 'yesterday', 1)
    local_db = root / 'hermes-closed.db'
    write_hermes(local_db, mark)

    ref_args = ['node', '-e', REFERENCE, str(args.reference), str(args.scanner), distro]
    reference = json.loads(subprocess.run(ref_args, input=json.dumps(env), text=True,
                                         capture_output=True, check=True, timeout=65).stdout)
    assert reference == {'windows': 350, 'wsl': 630, 'merged': 980}, reference
    off = host_compare(args.exe, args.scanner, env, root, 350, lambda *_: {})

    config = Path(env['TOKSCALE_CONFIG_DIR']).with_name('usage') / 'collection.json'
    config.parent.mkdir(exist_ok=True)
    config.write_text(json.dumps({'scan_wsl': True}), encoding='utf-8')

    def enabled(process, ready, port, secret):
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
        return {'yesterday': prior, 'hermes_after_export': 1650,
                'export_refresh_ms': elapsed, 'today_after_update': updated['totalTokens'],
                'file_refresh_ms': refresh}

    on = host_compare(args.exe, args.scanner, env, root, 630, enabled)

    subprocess.run(['wsl.exe', '--terminate', distro], capture_output=True, check=True, timeout=15)
    keepalive.wait(timeout=15)
    # Sample WSL after termination before starting a fresh Windows process.
    # Prior UNC access may still affect this check after the reader exits.
    deadline = time.monotonic() + 3
    samples = []
    while time.monotonic() < deadline:
        samples.append(bool(running()))
        time.sleep(0.2)
    followup = None if any(samples) else stopped_profile(args, root / 'stopped-after-live')
    return {'reference': reference, 'disabled': off, 'enabled': on,
            'after_live': {'any_running_without_app': any(samples),
                           'no_app_samples': len(samples), 'fresh_app': followup}}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--exe', type=Path, required=True)
    parser.add_argument('--scanner', type=Path, required=True)
    parser.add_argument('--reference', type=Path, required=True)
    parser.add_argument('--receipt', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True)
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
        stopped = stopped_profile(args, root / 'stopped-before-live')
        assert not stopped['any_running_after_first_report'] and not stopped['any_running_after_exit']
        command = ['wsl.exe', '--distribution', distro, '--exec', '/bin/sleep', '300']
        with subprocess.Popen(command, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL) as keepalive:
            try:
                repeat_until(lambda: distro if running() == [distro] else None,
                             'fixture WSL startup', keepalive, timeout=15)
                data = replay(args, root, distro, keepalive)
            finally:
                if keepalive.poll() is None:
                    keepalive.terminate()
                if distro in running():
                    subprocess.run(['wsl.exe', '--terminate', distro],
                                   capture_output=True, check=True, timeout=15)
    data['stopped_before_live'] = stopped
    data['app_exe_sha256'] = scanner_hash(args.exe)
    data['scanner_sha256'] = SCANNER_SHA256
    data['windows_build'] = platform.version()
    args.output.write_text(json.dumps(data, indent=2) + '\n', encoding='utf-8')
    print(json.dumps(data, indent=2))


if __name__ == '__main__':
    main()
