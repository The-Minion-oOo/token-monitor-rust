"""Check Codex proxy handoff with pinned reference settings and local-only test proxies."""

import argparse
from contextlib import ExitStack
import hashlib
import json
import os
from pathlib import Path
from queue import Empty
import socketserver
import subprocess
import tempfile
from threading import Thread
import time

from windows_activity import run_app
from windows_baseline import RenderEvents, roots_and_settings, send_command
from windows_codex_switching import DEFAULT, WORK, replies
from windows_quota_history import mock_codex

KEYS = ('HTTP_PROXY', 'HTTPS_PROXY', 'ALL_PROXY', 'NO_PROXY')


class LocalProxy(socketserver.TCPServer):
    def __init__(self, stack, success=True):
        self.hits = []
        self.reply_ok = success
        super().__init__(('127.0.0.1', 0), self.Receive)
        stack.callback(self.server_close)
        Thread(target=self.serve_forever, daemon=True).start()
        stack.callback(self.shutdown)

    @property
    def address(self):
        return f'http://127.0.0.1:{self.server_address[1]}'

    class Receive(socketserver.StreamRequestHandler):
        def handle(self):
            self.request.settimeout(3)
            request_line = self.rfile.readline(256).strip()
            self.server.hits.append(request_line.decode('ascii'))
            status = b'200 Connection established' if self.server.reply_ok else b'502 Fixture rejection'
            self.wfile.write(b'HTTP/1.1 ' + status + b'\r\nContent-Length: 0\r\n\r\n')


def reference(root, dependencies, config, inherited):
    code = """
const fs = require('node:fs');
const path = require('node:path');
const { createLimitsCliEnvironment } = require(path.join(process.argv[1], 'src/electron/limits/cliEnvironment.js'));
const fixture = JSON.parse(fs.readFileSync(0, 'utf8'));
const getEnv = createLimitsCliEnvironment({getSettings:()=>fixture.settings,platform:'win32'});
getEnv(fixture.env).then(env => console.log(JSON.stringify(env)));
"""
    fixture = {'settings': {'proxyUrl': config['address'], 'noProxy': config['bypass']}, 'env': inherited}
    env = dict(os.environ)
    if dependencies is not None:
        env['NODE_PATH'] = str(dependencies)
    result = subprocess.run(['node', '-e', code, str(root)], env=env, check=True, encoding='utf-8',
                             input=json.dumps(fixture), capture_output=True, timeout=10)
    return json.loads(result.stdout)


def check(exe, scanner, ref_root, deps, root, inherited_proxy, app_proxy, bad_proxy):
    _, env = roots_and_settings(root)
    mock_codex(root)
    env['PATH'] = str(root) + os.pathsep + env['PATH']
    default = Path(env['CODEX_HOME'])
    work = root / 'test-work'
    default.mkdir()
    work.mkdir()
    replies(default, 12, 'fixture-one', 'fixture-default-workspace')
    replies(work, 41, 'fixture-two', 'fixture-second-workspace')
    inherited = {'HTTP_PROXY': inherited_proxy.address, 'HTTPS_PROXY': inherited_proxy.address,
                 'ALL_PROXY': inherited_proxy.address, 'NO_PROXY': 'inherited.fixture.invalid'}
    env.update(inherited)
    usage_dir = Path(env['TOKSCALE_CONFIG_DIR']).with_name('usage')
    config_file = usage_dir / 'codex-proxy.json'
    observations = []
    configured = {'address': app_proxy.address, 'bypass': '*.example.test ; ::1'}
    expected = reference(ref_root, deps, configured, inherited)
    assert expected.get('ALL_PROXY') is None
    assert all(expected[key] == app_proxy.address for key in ('HTTP_PROXY', 'HTTPS_PROXY'))
    assert 'inherited.fixture.invalid' not in expected['NO_PROXY']
    assert '.example.test' in expected['NO_PROXY'] and '127.0.0.0/8' in expected['NO_PROXY']

    def mock_expected(choices):
        payload = ''.join(choices.get(key, '') + '\n' for key in KEYS)
        for home in (default, work):
            (home / 'mock-proxy-expected.txt').write_text(payload, encoding='utf-8')

    def collect(process, invalid_file=None):
        events = RenderEvents(process)
        marker = 0

        def command(text):
            nonlocal marker
            marker = time.perf_counter()
            send_command(process, text)

        def get(predicate):
            deadline = time.perf_counter() + 15
            while time.perf_counter() < deadline:
                try:
                    item = events.events.get(timeout=max(0.01, deadline-time.perf_counter()))
                except Empty:
                    break
                if isinstance(item, Exception):
                    raise item
                when, event = item
                if when >= marker and predicate(event):
                    return {**event, 'elapsed_ms': round((when-marker)*1000, 1)}
            raise AssertionError('Expected loopback proxy result')

        def quota(amount=None):
            return get(lambda event: event['event'] == 'codexlimits' and (
                event['status'] == 'unavailable' if amount is None
                else event['status'] == 'current' and amount in event['rows']))

        def route(value, status='saved'):
            command('save-codex-proxy ' + json.dumps(value))
            get(lambda event: event['event'] == 'codexproxy' and event['status'] == status)

        if invalid_file is not None:
            before = len(inherited_proxy.hits) + len(app_proxy.hits) + len(bad_proxy.hits)
            command('codex-limits')
            observations.append({'scenario': 'invalid saved configuration blocks child routing',
                                 'case': invalid_file, 'result': quota()})
            after = len(inherited_proxy.hits) + len(app_proxy.hits) + len(bad_proxy.hits)
            assert before == after
        else:
            command('codex-limits')
            observations.append({'scenario': 'inherited route reaches first local proxy',
                                 'result': quota('88% left')})
            assert len(inherited_proxy.hits) == 1
            mock_expected(expected)
            route(configured)
            observations.append({'scenario': 'override matches Javis child environment',
                                 'result': quota('88% left')})
            assert len(inherited_proxy.hits) == 1 and len(app_proxy.hits) == 1
            config = config_file.read_bytes()
            route({'address': 'http://user:must-not-save@127.0.0.1:9999', 'bypass': ''}, 'invalid')
            route({'address': app_proxy.address, 'bypass': ' ' * 1999 + '*.example.test'}, 'invalid')
            assert config_file.read_bytes() == config and len(app_proxy.hits) == 1

            command('register-codex-profile ' + json.dumps({'label': 'Test profile', 'home': str(work)}))
            get(lambda event: event['event'] == 'codexprofile' and event['status'] == 'saved')
            command('check-codex-profile ' + json.dumps(WORK))
            get(lambda event: event['event'] == 'codexprofile'
                and event['status'] == 'preview' and event['selected'] == DEFAULT)
            command('confirm-codex-profile')
            get(lambda event: event['event'] == 'codexprofile'
                and event['status'] == 'active' and event['selected'] == WORK)
            observations.append({'scenario': 'second profile through the same proxy',
                                 'result': quota('59% left')})
            assert len(app_proxy.hits) == 3 and len(inherited_proxy.hits) == 1
            command('codex-limits')
            quota('59% left')
            history = json.loads((usage_dir / 'codex-quota-history.json').read_text())
            assert sorted(records[0]['windows'][0]['used'] for records in history.values()) == [12.0, 41.0]
            observations.append({'scenario': 'account histories stay separate', 'scopes': len(history)})

            failed_route = {**configured, 'address': bad_proxy.address}
            mock_expected(reference(ref_root, deps, failed_route, inherited))
            route(failed_route)
            observations.append({'scenario': 'failed proxy keeps request off inherited route',
                                 'result': quota()})
            assert len(inherited_proxy.hits) == 1 and len(bad_proxy.hits) == 1

            mock_expected(inherited)
            route({'address': '', 'bypass': ''})
            observations.append({'scenario': 'clearing override restores inherited route',
                                 'result': quota('59% left')})
            assert len(inherited_proxy.hits) == 2

            subprocess.run([exe, '--claude-statusline'], env=env, input=b'{}', check=True,
                           capture_output=True, timeout=10)
            before = len(inherited_proxy.hits)
            command('claude-limits')
            get(lambda event: event['event'] == 'claudelimits' and event['status'] == 'empty')
            assert len(inherited_proxy.hits) == before
            observations.append({'scenario': 'Claude status line stays local', 'network_requests': 0})
        send_command(process, 'quit')
        assert process.wait(timeout=10) == 0

    mock_expected(inherited)
    command = [exe, '--benchmark', '--scanner', scanner]
    run_app(root, env, command, collect, rust=True)
    for case, config in [('unsupported scheme', '{"address":"socks5://127.0.0.1:9999","bypass":""}'),
                         ('missing fields', '{}'), ('positional array', '["",""]')]:
        config_file.write_text(config, encoding='utf-8')
        run_app(root, env, command, lambda process: collect(process, case), rust=True)
        assert config_file.read_text(encoding='utf-8') == config
    assert all(hit == 'CONNECT quota.fixture.invalid:443 HTTP/1.1'
               for proxy in (inherited_proxy, app_proxy, bad_proxy) for hit in proxy.hits)
    return {'observations': observations,
            'loopback_requests': {'inherited': len(inherited_proxy.hits),
                                  'override': len(app_proxy.hits), 'rejected': len(bad_proxy.hits)},
            'reference_no_proxy': expected['NO_PROXY']}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--exe', type=Path, required=True)
    parser.add_argument('--scanner', type=Path, required=True)
    parser.add_argument('--javis', type=Path, required=True)
    parser.add_argument('--node-modules', type=Path)
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    exe = args.exe.resolve(strict=True)
    scanner = args.scanner.resolve(strict=True)
    with tempfile.TemporaryDirectory(prefix='token-monitor-proxy-') as directory, ExitStack() as stack:
        proxies = [LocalProxy(stack), LocalProxy(stack), LocalProxy(stack, success=False)]
        result = check(exe, scanner, args.javis.resolve(strict=True),
                       args.node_modules, Path(directory), *proxies)
    with exe.open('rb') as artifact:
        result['exe_sha256'] = hashlib.file_digest(artifact, 'sha256').hexdigest()
    args.output.write_text(json.dumps(result, indent=2) + '\n', encoding='utf-8')
    print(f"Verified {len(result['observations'])} Windows proxy routing and isolation checks.")


if __name__ == '__main__':
    main()
