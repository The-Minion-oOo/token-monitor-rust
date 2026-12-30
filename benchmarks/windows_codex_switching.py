"""Verify Windows Codex account preview, confirmation, and rollback with isolated test profiles."""

import argparse
import base64
import hashlib
import json
import os
from pathlib import Path
from queue import Empty
import stat
import tempfile
import time

from windows_activity import run_app
from windows_baseline import RenderEvents, roots_and_settings, send_command
from windows_quota_history import mock_codex

DEFAULT = 'Default'
WORK = {'Saved': 0}
UNAVAILABLE = {'Saved': 1}


def replies(home, percent, user=None, workspace=None):
    account = {'account': None}
    if user and workspace:
        account = {
            'account': {'type': 'chatgpt', 'email': 'same@example.invalid', 'workspaceName': workspace},
            'userId': user,
            'workspaceRouting': {'chatgptAccountId': workspace},
        }
    rows = [{}, {'rateLimits': {'primary': {'usedPercent': percent, 'windowDurationMins': 300}}},
            account, account]
    (home / 'mock-quota-replies.txt').write_text(
        ''.join(json.dumps({'id': i, 'result': row}) + '\n' for i, row in enumerate(rows, 1)),
        encoding='utf-8',
    )


def check(exe, scanner, root):
    _, env = roots_and_settings(root)
    mock_codex(root)
    env['PATH'] = str(root) + os.pathsep + env['PATH']
    for name in ('OPENAI_API_KEY', 'CODEX_API_KEY', 'CODEX_ACCESS_TOKEN'):
        env[name] = 'generated-credential-must-stay-outside-the-probe'
    default_home = Path(env['CODEX_HOME'])
    work = root / 'work-codex'
    unavailable = root / 'signed-out-codex'
    for home in (default_home, work, unavailable):
        home.mkdir()
    auth_files = {
        default_home / 'auth.json': b'{"account":{"email":"default@example.invalid"}}',
        work / 'auth.json': b'{"account":{"email":"work@example.invalid"}}',
    }
    for file, data in auth_files.items():
        file.write_bytes(data)
    replies(default_home, 18, 'fixture-default', 'fixture-personal')
    replies(work, 40, 'fixture-work', 'fixture-business')
    replies(unavailable, 25)
    profile_file = Path(env['TOKSCALE_CONFIG_DIR']).with_name('usage') / 'codex-quota-profiles.json'
    observations = []

    def assert_auth_unchanged():
        assert all(file.read_bytes() == data for file, data in auth_files.items())
        assert not (unavailable / 'auth.json').exists()

    def active():
        return json.loads(profile_file.read_text(encoding='utf-8'))['active']

    def collect(process, restart):
        events = RenderEvents(process)
        marker = time.perf_counter()

        def event(expect):
            stop = time.perf_counter() + 15
            last = None
            while time.perf_counter() < stop:
                try:
                    item = events.events.get(timeout=max(0.01, stop-time.perf_counter()))
                except Empty:
                    break
                if isinstance(item, Exception):
                    raise item
                at, payload = item
                if at >= marker and expect(payload):
                    return at
                if at >= marker and payload['event'] in ('codexprofile', 'codexlimits'):
                    last = payload
            raise AssertionError(f'Expected Codex profile or quota event. Last event was {last}.')

        def issue(command):
            nonlocal marker
            marker = time.perf_counter()
            send_command(process, command)

        def live(remaining=None):
            event(lambda payload: payload['event'] == 'codexlimits'
                  and (payload['status'] == 'unavailable' if remaining is None
                       else payload['status'] == 'current' and remaining in payload['rows']))

        def change(scenario, command, status, selected):
            issue(command)
            at = event(lambda payload: payload['event'] == 'codexprofile'
                       and payload['status'] == status and payload['selected'] == selected)
            assert active() == selected
            assert_auth_unchanged()
            observations.append({'scenario': scenario, 'result': status,
                                 'selected': selected, 'elapsed_ms': round((at-marker)*1000, 1)})

        def probe(scenario, choice, expected, status='preview'):
            change(scenario, 'check-codex-profile ' + json.dumps(choice), status, expected)

        issue('codex-limits')
        if not restart:
            live('82% left')
            for label, home in [('Work', work), ('Signed out', unavailable)]:
                change('register ' + label,
                       'register-codex-profile ' + json.dumps({'label': label, 'home': str(home)}),
                       'saved', DEFAULT)
            change('reject a non-local profile folder',
                   'register-codex-profile ' + json.dumps({'label': 'Network', 'home': r'\\localhost\fixture-share'}),
                   'failed', DEFAULT)
            probe('preview keeps default selection', WORK, DEFAULT)
            change('cancel preview', 'cancel-codex-profile', 'cancelled', DEFAULT)
            probe('preview work before identity drift', WORK, DEFAULT)
            replies(work, 44, 'fixture-work', 'fixture-changed')
            change('account drift cancels confirmation', 'confirm-codex-profile', 'failed', DEFAULT)
            replies(work, 40, 'fixture-work', 'fixture-business')
            probe('preview before a persistence failure', WORK, DEFAULT)
            original = profile_file.read_bytes()
            profile_file.chmod(stat.S_IREAD)
            try:
                change('failed settings save keeps default', 'confirm-codex-profile', 'failed', DEFAULT)
                assert profile_file.read_bytes() == original
            finally:
                profile_file.chmod(stat.S_IWRITE | stat.S_IREAD)
            probe('verified preview before switching', WORK, DEFAULT)
            change('confirm work', 'confirm-codex-profile', 'active', WORK)
            live('60% left')
            probe('signed-out profile cannot replace work', UNAVAILABLE, WORK, 'failed')
        else:
            live('60% left')
            assert active() == WORK
            observations.append({'scenario': 'restart restores work', 'result': 'active', 'selected': WORK})
            replies(work, 99, 'fixture-other', 'fixture-other')
            issue('codex-limits')
            live()
            assert active() == WORK
            observations.append({'scenario': 'refresh rejects replaced workspace', 'result': 'failed',
                                 'selected': WORK})
            probe('default profile preview', DEFAULT, WORK)
            change('confirm default again', 'confirm-codex-profile', 'active', DEFAULT)
            live('82% left')
            replies(default_home, 90, 'fixture-other', 'fixture-other')
            issue('codex-limits')
            live()
            assert active() == DEFAULT
            observations.append({'scenario': 'confirmed default rejects replaced account',
                                 'result': 'failed', 'selected': DEFAULT})
        send_command(process, 'quit')
        assert process.wait(timeout=10) == 0

    command = [exe, '--benchmark', '--scanner', scanner]
    run_app(root, env, command, lambda process: collect(process, False), rust=True)
    run_app(root, env, command, lambda process: collect(process, True), rust=True)
    assert_auth_unchanged()
    observations.append({'scenario': 'default and managed authentication files unchanged', 'result': 'preserved'})
    content = profile_file.read_text(encoding='utf-8')
    assert 'same@example.invalid' not in content
    assert 'fixture-business' not in content and 'fixture-work' not in content
    return observations


def sign_in(email, account, renewal):
    """A sign-in as Codex writes it. Every value in it is made up."""
    claims = {'email': email, 'https://api.openai.com/auth': {'chatgpt_account_id': account}}
    claims = base64.urlsafe_b64encode(json.dumps(claims).encode()).decode().rstrip('=')
    return json.dumps({'OPENAI_API_KEY': None, 'tokens': {
        'id_token': f'e30.{claims}.c2ln', 'access_token': 'generated', 'refresh_token': renewal, 'account_id': account}})


def add_account(state, label, slot, auth):
    """An account as the app adds it: a marked folder of its own that Codex signed in to."""
    home = state / 'codex-accounts' / f'account-{slot:016X}'
    home.mkdir(parents=True)
    (home / '.token-monitor-account').write_bytes(b'token-monitor-codex-account-v1')
    (home / 'config.toml').write_text('cli_auth_credentials_store = "file"\n')
    (home / 'auth.json').write_text(auth)
    return home, {'label': label, 'home': str(home), 'binding': None, 'beside': True, 'slot': slot, 'app_managed': True}


def check_sign_in(exe, scanner, root):
    """Switches Codex itself between two accounts, and back after Codex renewed its sign-in."""
    _, env = roots_and_settings(root)
    mock_codex(root)
    env['PATH'] = str(root) + os.pathsep + env['PATH']
    codex = Path(env['CODEX_HOME'])
    codex.mkdir()
    state = Path(env['TOKSCALE_CONFIG_DIR']).with_name('usage')
    state.mkdir(exist_ok=True)
    (codex / 'auth.json').write_text(sign_in('home@example.invalid', 'one', 'home-1'))
    work, profile = add_account(state, 'Work', 2, sign_in('work@example.invalid', 'two', 'work-1'))
    profiles = state / 'codex-quota-profiles.json'
    profiles.write_text(json.dumps({'profiles': [profile], 'last_slot': 2}))
    replies(codex, 18, 'fixture-home', 'one')
    replies(work, 40, 'fixture-work', 'two')
    renewal = lambda home: json.loads((home / 'auth.json').read_text())['tokens']['refresh_token']
    observations = []

    def collect(process):
        events = RenderEvents(process)

        def switch(scenario, slot, status):
            marker = time.perf_counter()
            send_command(process, f'switch-codex-account {slot}')
            stop = marker + 30
            while True:
                item = events.events.get(timeout=max(0.01, stop - time.perf_counter()))
                if isinstance(item, Exception):
                    raise item
                at, payload = item
                if at >= marker and payload['event'] == 'codexprofile':
                    break
            assert payload['status'] == status, payload
            observations.append({'scenario': scenario, 'result': status, 'elapsed_ms': round((at - marker) * 1000, 1)})

        send_command(process, 'codex-limits')
        # Checks of both accounts run now, and the switch waits for them.
        time.sleep(2)
        switch('codex gets the added account', 2, 'switched')
        assert renewal(codex) == 'work-1'
        saved = json.loads(profiles.read_text(encoding='utf-8'))
        kept = saved['profiles'][1]
        assert (kept['label'], kept['slot'], kept['app_managed']) == ('home@example.invalid', 3, True)
        home = Path(kept['home'])
        assert renewal(home) == 'home-1'
        replies(home, 18, 'fixture-home', 'one')
        (codex / 'auth.json').write_text(sign_in('work@example.invalid', 'two', 'work-2'))
        switch('back, with the renewed sign-in kept', 3, 'switched')
        assert (renewal(codex), renewal(work)) == ('home-1', 'work-2')
        (codex / 'config.toml').write_text('cli_auth_credentials_store = "keyring"\n')
        switch('a password store is left alone', 2, 'not-switched')
        assert (renewal(codex), renewal(work)) == ('home-1', 'work-2')
        send_command(process, 'quit')
        assert process.wait(timeout=10) == 0

    run_app(root, env, [exe, '--benchmark', '--scanner', scanner], collect, rust=True)
    assert not list(codex.glob('.token-monitor-*')), 'a temporary file stayed'
    return observations


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--exe', type=Path, required=True)
    parser.add_argument('--scanner', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    if not __debug__:
        parser.error('Run with assertions enabled')
    exe = args.exe.resolve(strict=True)
    scanner = args.scanner.resolve(strict=True)
    with tempfile.TemporaryDirectory(prefix='token-monitor-codex-switch-') as temp:
        observations = check(exe, scanner, Path(temp))
    with tempfile.TemporaryDirectory(prefix='token-monitor-codex-sign-in-') as temp:
        observations += check_sign_in(exe, scanner, Path(temp))
    with exe.open('rb') as artifact:
        result = {'exe_sha256': hashlib.file_digest(artifact, 'sha256').hexdigest(),
                  'observations': observations}
    args.output.write_text(json.dumps(result, indent=2) + '\n', encoding='utf-8')
    print(f'Verified {len(observations)} Windows Codex profile transitions.')


if __name__ == '__main__':
    main()
