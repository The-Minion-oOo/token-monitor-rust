"""Check Linux tray and sign-in behavior on a private D-Bus session."""

import argparse
from contextlib import contextmanager
from datetime import datetime, timezone
import json
from pathlib import Path
from queue import Queue
import shutil
import subprocess
import sys
import tempfile
from threading import Thread
import time

import dbus
from dbus.mainloop.glib import DBusGMainLoop
import dbus.service
from gi.repository import GLib

from headless_agent import write_claude, write_codex
from linux_desktop import isolated_env
from native_desktop import running


WATCHER = 'org.kde.StatusNotifierWatcher'
PROPERTIES = 'org.freedesktop.DBus.Properties'


class Watcher(dbus.service.Object):
    def __init__(self, host):
        self.host = host
        self.name = dbus.service.BusName(WATCHER, bus=dbus.SessionBus(), do_not_queue=True)
        super().__init__(self.name, '/StatusNotifierWatcher')

    @dbus.service.method(WATCHER, in_signature='s')
    def RegisterStatusNotifierItem(self, service):
        print(str(service), flush=True)

    @dbus.service.method(PROPERTIES, in_signature='ss', out_signature='v')
    def Get(self, interface, name):
        if interface == WATCHER and name == 'IsStatusNotifierHostRegistered':
            return dbus.Boolean(self.host)
        raise dbus.exceptions.DBusException('Unknown status notifier property')

    @dbus.service.method(WATCHER, in_signature='b')
    def TestSetHostRegistered(self, registered):
        self.host = bool(registered)


@contextmanager
def watcher(host):
    option = '--host' if host else '--no-host'
    args = [sys.executable, '-B', str(Path(__file__).resolve()), option]
    with subprocess.Popen(args, stdout=subprocess.PIPE, text=True) as process:
        records = Queue()

        def read():
            for line in process.stdout:
                records.put(line.strip())
            records.put(None)

        Thread(target=read, daemon=True).start()
        try:
            assert records.get(timeout=12) == 'ready'
            service = records.get(timeout=12)
            assert service and service.startswith('org.kde.StatusNotifierItem-')
            yield service
        finally:
            process.terminate()
            try:
                process.wait(timeout=4)
            except subprocess.TimeoutExpired:
                process.kill()
                process.wait(timeout=4)


def choose(bus, service, label):
    menu = dbus.Interface(bus.get_object(service, '/MenuBar'), 'com.canonical.dbusmenu')
    _, layout = menu.GetLayout(0, -1, dbus.Array([], signature='s'))
    for entry, properties, _ in layout[2]:
        if properties.get('label') == label:
            menu.Event(entry, 'clicked', dbus.Int32(0, variant_level=1), 0)
            return
    raise AssertionError(f'Missing tray action {label}')


def wait_x11_map(window, visible, env=None):
    expected = 'IsViewable' if visible else 'IsUnMapped'
    deadline = time.monotonic() + 5
    observed = ''
    while time.monotonic() < deadline:
        result = subprocess.run(['xwininfo', '-id', hex(window)], env=env, text=True, capture_output=True, timeout=2)
        if f'Map State: {expected}' in result.stdout:
            return
        observed = result.stderr.strip() or next(
            (line.strip() for line in result.stdout.splitlines() if 'Map State:' in line), 'no map state')
        time.sleep(0.05)
    raise AssertionError(f'X11 window did not become {expected}. Last observation was {observed}')


def verify_launch_entry(entry, exe, scanner=None):
    subprocess.run(['desktop-file-validate', str(entry)], check=True)
    key_file = GLib.KeyFile()
    key_file.load_from_file(str(entry), GLib.KeyFileFlags.NONE)
    ok, argv = GLib.shell_parse_argv(key_file.get_string('Desktop Entry', 'Exec'))
    expected = [str(exe)]
    if scanner is not None:
        expected.extend(('--scanner', str(scanner)))
    assert ok and [value.replace('%%', '%') for value in argv] == expected


def check_launch(command, wait, entry, exe, scanner):
    assert not entry.exists()
    command('login-on')
    wait(start_at_login='on')
    verify_launch_entry(entry, exe, scanner)
    command('login-off')
    wait(start_at_login='off')
    assert not entry.exists()
    different = '[Desktop Entry]\nType=Application\nName=Another app\nExec=/bin/true\n'
    entry.write_text(different, encoding='utf-8')
    command('login-on')
    wait(start_at_login='otherEntry')
    assert entry.read_text(encoding='utf-8') == different


def replay(exe, scanner, backend, root):
    env = isolated_env(root)
    home = Path(env['HOME'])
    copy = Path(shutil.copy2(scanner, root / 'tok $`"\\%f scale'))
    now = datetime.now(timezone.utc)
    codex = write_codex(home, now, 1)
    write_claude(home, now)
    entry = Path(env['XDG_CONFIG_HOME']) / 'autostart' / 'token-monitor-rust.desktop'
    bus = dbus.SessionBus()
    with running(exe, None, env, root / 'desktop.log', scanner=copy, stop_by_command=False) as (command, wait):
        initial = wait(backend=backend, visible=True, tray=False, tokens=350)
        with watcher(False):
            command('hide')
            wait(visible=True, tray=False)
        with watcher(True) as service:
            wait(visible=True, tray=True)
            item = bus.get_object(service, '/StatusNotifierItem')
            pixmaps = item.Get('org.kde.StatusNotifierItem', 'IconPixmap', dbus_interface=PROPERTIES)
            # The panel picks the size it needs, with four bytes for each pixel.
            sizes = [(int(width), int(height), len(pixels)) for width, height, pixels in pixmaps]
            assert sizes == [(size, size, size * size * 4) for size in (16, 22, 24, 32, 44, 48)], sizes
            item.Activate(0, 0, dbus_interface='org.kde.StatusNotifierItem')
            x11 = backend == 'x11'
            wait(visible=not x11, tray=True)
            if x11:
                wait_x11_map(initial['window_id'], False)
            choose(bus, service, 'Dashboard')
            wait(page='Dashboard', visible=True, tray=True)
            if x11:
                wait_x11_map(initial['window_id'], True)
            write_codex(home, now, 2, codex)
            choose(bus, service, 'Refresh')
            wait(page='Dashboard', tokens=490, stale=False)
            command('hide')
            wait(visible=not x11, tray=True)
            host = dbus.Interface(bus.get_object(WATCHER, '/StatusNotifierWatcher'), WATCHER)
            host.TestSetHostRegistered(False)
            wait(visible=True, tray=False)
            if x11:
                wait_x11_map(initial['window_id'], True)
            host.TestSetHostRegistered(True)
            wait(visible=True, tray=True)
            command('hide')
            wait(visible=not x11, tray=True)
        wait(visible=True, tray=False)
        if x11:
            wait_x11_map(initial['window_id'], True)
        with watcher(True) as service:
            wait(visible=True, tray=True)
            check_launch(command, wait, entry, exe, copy)
            choose(bus, service, 'Home')
            wait(page='Home', visible=True, tokens=490)
            choose(bus, service, 'Quit')

    (root / 'tokscale').symlink_to(copy)
    bare_env = dict(env, XDG_CONFIG_HOME=str(root / 'bare-config'))
    bare_entry = Path(bare_env['XDG_CONFIG_HOME']) / 'autostart' / 'token-monitor-rust.desktop'
    with running(exe, None, bare_env, root / 'bare-scanner.log', scanner=Path('tokscale')) as (command, wait):
        wait(backend=backend, visible=True, tokens=490, stale=False)
        check_launch(command, wait, bare_entry, exe, Path('tokscale'))
    return {'backend': backend, 'tray_registered': True, 'watcher_loss_recovered': True,
            'x11_hide_verified': backend == 'x11', 'tray_refresh_tokens': 490,
            'host_loss_recovered': True, 'start_at_login_entry_verified': True,
            'bare_scanner_lookup_preserved': True, 'foreign_entry_preserved': True}


def main():
    if len(sys.argv) == 2 and sys.argv[1] in ('--host', '--no-host'):
        DBusGMainLoop(set_as_default=True)
        watcher_service = Watcher(sys.argv[1] == '--host')
        print('ready', flush=True)
        GLib.MainLoop().run()
        return watcher_service
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--exe', type=Path, required=True)
    parser.add_argument('--scanner', type=Path, required=True)
    parser.add_argument('--backend', choices=['x11', 'wayland'], required=True)
    args = parser.parse_args()
    if not __debug__:
        parser.error('Run with Python assertions enabled')
    with tempfile.TemporaryDirectory(prefix='token-monitor-tray-') as directory:
        result = replay(args.exe.resolve(strict=True), args.scanner.resolve(strict=True),
                        args.backend, Path(directory))
    print(json.dumps(result))


if __name__ == '__main__':
    main()
