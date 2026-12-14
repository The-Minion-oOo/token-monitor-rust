
"""Replay shared Codex account labels and offline edits with generated profiles."""

import argparse
from contextlib import contextmanager
import json
import os
from pathlib import Path
import platform
import secrets
import tempfile
import time

from windows_activity import run_app
from windows_baseline import RenderEvents, port_for_run, repeat_until, roots_and_settings, send_command
from windows_codex_switching import replies
from windows_database_sources import SCANNER_SHA256
from windows_desktop_hub_client import JAVIS_HUB, command, host, ready, sha
from windows_hub_shared_settings import await_event
from windows_multi_device_hub import call
from windows_quota_history import mock_codex
from windows_saved_hubs import after_event, quit_client, saved


PATH = '/api/sync/settings/limitAccountPresentation'
PERSONAL = 'sha256:c1784c44188e47abc16a9cbcbf60d84e8f3367300484839ec7576f551d1e667b'
WORK = 'sha256:cb31362b1b214e443a6c8c9dc78e7c809a2377913677ce47e9e89d1d85cff9da'


class HubFixture:
    def __init__(self, args, root, mode):
        self.root = root
        self.mode = mode
        self.port = port_for_run()
        self.secret = secrets.token_urlsafe(24)
        self.address = f'http://127.0.0.1:{self.port}'
        if mode == 'rust':
            _, self.env = roots_and_settings(root)
            self.env['TOKEN_MONITOR_RUST_HUB_SECRET'] = self.secret
            self.argv = command(args.exe, args.scanner, self.port)
        else:
            root.mkdir(parents=True)
            self.env = dict(os.environ, TOKEN_MONITOR_SECRET=self.secret)
            self.argv = ['node', '-e', JAVIS_HUB, str(args.reference), str(self.port),
                         str(root / 'devices.json'), '0']

    @contextmanager
    def running(self):
        with host(self.argv, self.root, self.env) as process:
            ready(self.port, self.secret, 0, self.mode, process)
            yield

    def document(self):
        status, document = call(self.port, self.secret, PATH)
        assert status == 200
        return document

    def write(self, value):
        status, saved = call(self.port, self.secret, PATH,
                             {'baseRevision': self.document()['revision'], 'value': value}, 'PUT')
        assert status == 200 and saved['value'] == value
        return saved


def value_for(personal):
    return {'codex': {'labels': {PERSONAL: personal, WORK: 'Work account'}, 'order': [PERSONAL, WORK]}}


def launch_codex(client, events, start, label=None):
    send_command(client, 'codex-limits')
    return await_event(events, start, 'Codex quota card',
                       lambda row: row['event'] == 'codexlimits' and row['status'] == 'current'
                       and '82% left' in row['rows'] and (label is None or label in row['rows']))


def replay(args, root, mode):
    primary = HubFixture(args, root / 'primary', mode)
    secondary = HubFixture(args, root / 'secondary', mode)
    client_root = root / 'client'
    _, env = roots_and_settings(client_root)
    mock_codex(client_root)
    env['PATH'] = str(client_root) + os.pathsep + env['PATH']
    codex_home = Path(env['CODEX_HOME'])
    codex_home.mkdir()
    work_home = client_root / 'work-codex'
    work_home.mkdir()
    replies(codex_home, 18, 'fixture-user', 'fixture-personal')
    replies(work_home, 40, 'fixture-work-user', 'fixture-business')
    launch = [str(args.exe), '--benchmark', '--scanner', str(args.scanner)]
    journal = Path(env['TOKSCALE_CONFIG_DIR']).with_name('usage') / 'hub-account-label-edits.json'

    def switch_account(client, events, choice, expected_label, remaining):
        mark = time.perf_counter()
        send_command(client, 'check-codex-profile ' + json.dumps(choice))
        after_event(events, mark, 'codexprofile', {'status': 'preview'})
        mark = time.perf_counter()
        send_command(client, 'confirm-codex-profile')
        await_event(events, mark, 'matched account after profile confirmation',
                    lambda row: row['event'] == 'codexlimits' and row['status'] == 'current'
                    and expected_label in row['rows'] and remaining in row['rows'])

    def first(client):
        events = RenderEvents(client)
        with primary.running():
            primary.write(value_for('Primary account'))
            mark, _, _ = saved(client, events, 'save', id=None, name='First',
                                address=primary.address, secret=primary.secret)
            after_event(events, mark, 'hubclient', {'status': 'connected', 'profile': 1})
            launch_codex(client, events, time.perf_counter(), 'Primary account')
            mark = time.perf_counter()
            send_command(client, 'register-codex-profile ' + json.dumps({'label': 'Fixture work', 'home': str(work_home)}))
            after_event(events, mark, 'codexprofile', {'status': 'saved', 'selected': 'Default'})
            switch_account(client, events, {'Saved': 0}, 'Work account', '60% left')
            switch_account(client, events, 'Default', 'Primary account', '82% left')
            replies(codex_home, 35, 'fixture-user', 'fixture-personal')
            mark = time.perf_counter()
            primary.write(value_for('Updated by another client'))
            await_event(events, mark, 'label changed without a fresh quota reading',
                        lambda row: row['event'] == 'codexlimits'
                        and 'Updated by another client' in row['rows'] and '82% left' in row['rows'])
            replies(codex_home, 18, 'fixture-user', 'fixture-personal')
            mark = time.perf_counter()
        after_event(events, mark, 'hubclient', {'status': 'reconnecting', 'profile': 1})
        mark = time.perf_counter()
        send_command(client, 'hub-codex-label ' + json.dumps('Offline account name'))
        after_event(events, mark, 'hubaccountlabel', {'status': 'queued'})
        raw = journal.read_text(encoding='utf-8')
        for private in ('same@example.invalid', 'fixture-personal', str(codex_home),
                        primary.secret, secondary.secret, primary.address, secondary.address):
            assert private not in raw
        quit_client(client)

    def restarted(client):
        events = RenderEvents(client)
        baseline = secondary.write(value_for('Second account'))
        mark, _, _ = saved(client, events, 'save', id=None, name='Second',
                            address=secondary.address, secret=secondary.secret)
        after_event(events, mark, 'hubclient', {'status': 'connected', 'profile': 2})
        launch_codex(client, events, time.perf_counter(), 'Second account')
        assert secondary.document() == baseline

        with primary.running():
            changed = primary.document()['value']
            changed['claude'] = {'labels': {'fixture': 'Another account'}, 'order': []}
            primary.write(changed)
            mark, _, _ = saved(client, events, 'select', id=1)
            after_event(events, mark, 'hubclient', {'status': 'connected', 'profile': 1})

            def published():
                doc = primary.document()
                return doc if doc['value']['codex']['labels'][PERSONAL] == 'Offline account name' else None

            current = repeat_until(published, 'offline rename published to its own Hub', client, timeout=35)
            assert current['value']['claude'] == changed['claude']
            assert current['value']['codex']['labels'][WORK] == 'Work account'
            assert secondary.document() == baseline
            repeat_until(lambda: True if journal.read_text(encoding='utf-8').strip() == '{}' else None,
                         'acknowledged journal cleared', client, timeout=15)
            mark = time.perf_counter()
            send_command(client, 'hub-codex-label ' + json.dumps(''))
            after_event(events, mark, 'hubaccountlabel', {'status': 'queued'})
            repeat_until(lambda: True if primary.document()['value']['codex']['labels'][PERSONAL] == '' else None,
                         'explicit empty label stored', client, timeout=20)
            quit_client(client)

    with secondary.running():
        run_app(client_root, env, launch, first, True)
        run_app(client_root, env, launch, restarted, True)
    return {'automatic_read': True, 'workspace_labels_matched': True,
            'change_kept_quota_reading': True, 'restart_replayed_rename': True,
            'other_hub_preserved': True, 'other_labels_preserved': True, 'explicit_clear': True}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    if not __debug__:
        parser.error('Run with Python assertions enabled')
    for option in ('exe', 'scanner', 'reference', 'output'):
        parser.add_argument(f'--{option}', type=Path, required=True)
    args = parser.parse_args()
    for option in ('exe', 'scanner', 'reference'):
        setattr(args, option, getattr(args, option).resolve(strict=True))
    assert sha(args.scanner) == SCANNER_SHA256
    with tempfile.TemporaryDirectory(prefix='token-monitor-hub-account-replay-') as temp:
        root = Path(temp)
        rust = replay(args, root / 'rust', 'rust')
        javis = replay(args, root / 'javis', 'javis')
    assert rust == javis
    proof = {'rust': rust, 'javis': javis, 'app_exe_sha256': sha(args.exe),
             'scanner_sha256': sha(args.scanner), 'reference_hub_sha256': sha(args.reference / 'src/hub/server.js'),
             'windows_build': platform.version()}
    result = json.dumps(proof, indent=2) + '\n'
    args.output.write_text(result, encoding='utf-8')
    print(result, end='')


if __name__ == '__main__':
    main()
