"""Replay Linux Settings with a generated Hub and a temporary desktop keyring."""

import argparse
from contextlib import contextmanager
import json
from pathlib import Path
import secrets
import subprocess
import tempfile
import time

import dbus

from linux_desktop import isolated_env
from native_desktop import running
from standalone_hub import service


@contextmanager
def desktop_keyring(env):
    destination = 'org.freedesktop.secrets'
    bus = dbus.SessionBus()
    assert not bus.name_has_owner(destination), 'The fixture needs a private D-Bus session'
    args = ['gnome-keyring-daemon', '--foreground', '--components=secrets', '--unlock']
    password = secrets.token_urlsafe(24).encode('ascii')
    with subprocess.Popen(args, env=env, stdin=subprocess.PIPE, stdout=subprocess.DEVNULL,
                          stderr=subprocess.DEVNULL) as process:
        try:
            process.stdin.write(password)
            process.stdin.close()
            deadline = time.monotonic() + 10
            while not bus.name_has_owner(destination):
                if process.poll() is not None or time.monotonic() >= deadline:
                    raise RuntimeError('The private desktop keyring did not start')
                time.sleep(0.05)
            api = dbus.Interface(bus.get_object(destination, '/org/freedesktop/secrets'),
                                 'org.freedesktop.Secret.Service')
            if api.ReadAlias('default') == '/':
                login = api.ReadAlias('login')
                if login == '/':
                    login = dbus.ObjectPath('/org/freedesktop/secrets/collection/login')
                api.SetAlias('default', login)
            assert api.ReadAlias('default') != '/'
            yield
        finally:
            if process.poll() is None:
                process.terminate()
                try:
                    process.wait(timeout=4)
                except subprocess.TimeoutExpired:
                    process.kill()
                    process.wait(timeout=4)


def check_profile(profile, forbidden):
    for path in profile.rglob('*'):
        if path.is_file():
            data = path.read_bytes()
            assert not any(value.encode('ascii') in data for value in forbidden), 'Private value in the Linux profile'


def credential(wait, state, revision, **fields):
    return wait(settings=dict(fields, credential=state, credential_revision=revision, pending=False))


def replay(exe, hub, scanner, backend, root):
    env = isolated_env(root)
    if not env.get('XDG_RUNTIME_DIR'):
        runtime = root / 'runtime'
        runtime.mkdir(mode=0o700)
        env['XDG_RUNTIME_DIR'] = str(runtime)
    profile = root / 'profile'
    token, replacement = secrets.token_urlsafe(24), secrets.token_urlsafe(24)
    oversized = replacement + 'z' * (513 - len(replacement))
    forbidden = (token, replacement, oversized)
    appearance = {'theme': 'light', 'zoom': 120, 'hub_configured': True}

    with service(hub, root / 'hub', token) as (_, port, _, _), desktop_keyring(env):
        address = f'http://127.0.0.1:{port}'
        with running(exe, profile, env, root / 'first.log', scanner=scanner, forbidden=forbidden) as (command, wait):
            command('settings')
            wait(backend=backend, page='Settings', settings={'theme': 'system', 'zoom': 100})
            command('theme-light')
            command('zoom 120')
            wait(settings={'theme': 'light', 'zoom': 120})
            command(f'hub-address https://fixture:{token}@example.invalid')
            wait(settings={'hub_configured': False, 'notice': True})
            command('hub-address https://example.invalid/' + 'é' * 400)
            wait(settings={'hub_configured': False, 'notice': True})
            command(f'hub-address {address}')
            credential(wait, 'missing', 1, **appearance)
            command(f'hub-token {token}')
            credential(wait, 'stored', 2)
            command('hub-test')
            credential(wait, 'connected', 3)
        check_profile(profile, forbidden)

        with running(exe, profile, env, root / 'restart.log', scanner=scanner, forbidden=forbidden) as (command, wait):
            command('settings')
            credential(wait, 'stored', 1, **appearance)
            command(f'hub-draft {address}/another-hub')
            credential(wait, 'unknown', 1, notice=False)
            command(f'hub-token {replacement}')
            credential(wait, 'unknown', 1, notice=True)
            command('hub-test')
            credential(wait, 'unknown', 1, notice=True)
            command(f'hub-address {address}')
            credential(wait, 'stored', 2)
            command(f'hub-token {oversized}')
            credential(wait, 'stored', 2, notice=True)
            command('hub-test')
            credential(wait, 'connected', 3)
            command(f'hub-address {address}/another-hub')
            credential(wait, 'missing', 4)
            command(f'hub-address {address}')
            credential(wait, 'stored', 5)
            command(f'hub-token {replacement}')
            credential(wait, 'stored', 6)
            command('hub-test')
            credential(wait, 'rejected', 7)
            command(f'hub-token {token}')
            credential(wait, 'stored', 8)
            command('hub-test')
            credential(wait, 'connected', 9)
            command('hub-forget')
            credential(wait, 'missing', 10)
        check_profile(profile, forbidden)

        with running(exe, profile, env, root / 'forgot.log', scanner=scanner, forbidden=forbidden) as (command, wait):
            command('settings')
            credential(wait, 'missing', 1, **appearance)

        unavailable = dict(env, DBUS_SESSION_BUS_ADDRESS=f'unix:path={root / "missing-keyring.sock"}')
        with running(exe, profile, unavailable, root / 'unavailable.log', scanner=scanner,
                     forbidden=forbidden) as (command, wait):
            command('settings')
            credential(wait, 'keyringUnavailable', 1, **appearance)
            command(f'hub-token {token}')
            credential(wait, 'keyringUnavailable', 2)
        check_profile(profile, forbidden)

    return {'backend': backend, 'appearance_persisted': True, 'credential_persisted_after_restart': True,
            'hub_connection_verified': True, 'replacement_and_removal_verified': True,
            'credentials_scoped_to_hub': True, 'unavailable_keyring_no_plaintext': True}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--exe', type=Path, required=True)
    parser.add_argument('--hub', type=Path, required=True)
    parser.add_argument('--scanner', type=Path, required=True)
    parser.add_argument('--backend', choices=['x11', 'wayland'], required=True)
    args = parser.parse_args()
    if not __debug__:
        parser.error('Run with Python assertions enabled')
    with tempfile.TemporaryDirectory(prefix='token-monitor-keyring-') as directory:
        result = replay(args.exe.resolve(strict=True), args.hub.resolve(strict=True),
                        args.scanner.resolve(strict=True), args.backend, Path(directory))
    print(json.dumps(result))


if __name__ == '__main__':
    main()
