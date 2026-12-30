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
from native_desktop import picture, running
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
    found = 0
    for path in profile.rglob('*'):
        if path.is_file():
            data = path.read_bytes()
            found += 1
            assert not any(value.encode('ascii') in data for value in forbidden), f'Private value in {path.name}'
    assert found


def replay(exe, hub, scanner, backend, root):
    env = isolated_env(root)
    if not env.get('XDG_RUNTIME_DIR'):
        runtime = root / 'runtime'
        runtime.mkdir(mode=0o700)
        env['XDG_RUNTIME_DIR'] = str(runtime)
    profile = root / 'profile'
    # What the smaller app before this one saved.
    profile.mkdir()
    (profile / 'settings.json').write_text(json.dumps({'theme': 'light', 'zoom': 120}), encoding='utf-8')
    token, wrong = secrets.token_urlsafe(24), secrets.token_urlsafe(24)
    forbidden = (token, wrong)

    def save(command, address, secret):
        command('saved-hub ' + json.dumps({'action': 'save', 'name': 'Fixture', 'address': address,
                                           'secret': secret}))

    def client(wait, status):
        return wait(event='hubclient', status=status)

    with service(hub, root / 'hub', token) as (_, port, _, _), desktop_keyring(env):
        address = f'http://127.0.0.1:{port}'
        with running(exe, profile, env, root / 'first.log', scanner=scanner, forbidden=forbidden) as (command, wait):
            wait(event='desktop', backend=backend, visible=True)
            wait(event='appearance', dark=False, zoom=120)
            save(command, address, token)
            client(wait, 'connected')
            picture(command, wait, f'{backend}-connected')
        check_profile(profile, forbidden)

        with running(exe, profile, env, root / 'restart.log', scanner=scanner, forbidden=forbidden) as (command, wait):
            wait(event='desktop', backend=backend, visible=True)
            # The keyring gives the key back, so the saved Hub answers without a word.
            client(wait, 'connected')
            command(f'connect-hub {address} {wrong}')
            client(wait, 'unauthorized')
        check_profile(profile, forbidden)

        unavailable = dict(env, DBUS_SESSION_BUS_ADDRESS=f'unix:path={root / "missing-keyring.sock"}')
        fresh = root / 'profile without keyring'
        with running(exe, fresh, unavailable, root / 'unavailable.log', scanner=scanner,
                     forbidden=forbidden) as (command, wait):
            wait(event='desktop', backend=backend, visible=True)
            save(command, address, token)
            # The answer of the keyring comes from another thread.
            time.sleep(3)
            command('saved-hub ' + json.dumps({'action': 'inspect'}))
            wait(event='hubprofiles', error=True, ids=[])
        check_profile(fresh, forbidden)

    return {'backend': backend, 'earlier_appearance_kept': True, 'credential_persisted_after_restart': True,
            'hub_connection_verified': True, 'wrong_secret_rejected': True,
            'unavailable_keyring_no_plaintext': True}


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
