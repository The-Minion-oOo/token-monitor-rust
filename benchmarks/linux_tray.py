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
    """Picks an entry of the tray menu, also inside a submenu."""
    menu = dbus.Interface(bus.get_object(service, '/MenuBar'), 'com.canonical.dbusmenu')
    _, layout = menu.GetLayout(0, -1, dbus.Array([], signature='s'))
    pending = [layout]
    while pending:
        entry, properties, entries = pending.pop(0)
        if properties.get('label') == label and not entries:
            menu.Event(entry, 'clicked', dbus.Int32(0, variant_level=1), 0)
            return
        pending.extend(entries)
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


def verify_launch_entry(entry, exe):
    subprocess.run(['desktop-file-validate', str(entry)], check=True)
    key_file = GLib.KeyFile()
    key_file.load_from_file(str(entry), GLib.KeyFileFlags.NONE)
    ok, argv = GLib.shell_parse_argv(key_file.get_string('Desktop Entry', 'Exec'))
    assert ok and [value.replace('%%', '%') for value in argv] == [str(exe), '--start-in-tray']


def check_launch(command, wait, entry, exe):
    assert not entry.exists()
    command('login-on')
    wait(event='desktop', start_at_login=True)
    verify_launch_entry(entry, exe)
    command('login-off')
    wait(event='desktop', start_at_login=False)
    assert not entry.exists()
    different = '[Desktop Entry]\nType=Application\nName=Another app\nExec=/bin/true\n'
    entry.write_text(different, encoding='utf-8')
    command('login-on')
    wait(event='desktop', start_at_login=None)
    assert entry.read_text(encoding='utf-8') == different


def replay(exe, scanner, backend, root):
    env = isolated_env(root)
    home = Path(env['HOME'])
    x11 = backend == 'x11'
    copy = Path(shutil.copy2(scanner, root / 'tok $`"\\%f scale'))
    now = datetime.now(timezone.utc)
    codex = write_codex(home, now, 1)
    write_claude(home, now)
    entry = Path(env['XDG_CONFIG_HOME']) / 'autostart' / 'token-monitor-rust.desktop'
    bus = dbus.SessionBus()

    def desktop(wait, **expected):
        return wait(event='desktop', **expected)

    with running(exe, None, env, root / 'desktop.log', scanner=copy, stop_by_command=False) as (command, wait):
        initial = desktop(wait, backend=backend, visible=True, tray=False)

        def mapped(visible):
            if x11:
                wait_x11_map(initial['window_id'], visible)

        wait(event='render', tokens=350)
        with watcher(False):
            # Without a panel nothing would bring the window back, so it is only minimized. Wayland
            # then draws nothing until somebody opens it again.
            if x11:
                command('hide')
                time.sleep(1)
                mapped(True)
        with watcher(True) as service:
            desktop(wait, visible=True, tray=True)
            item = bus.get_object(service, '/StatusNotifierItem')
            pixmaps = item.Get('org.kde.StatusNotifierItem', 'IconPixmap', dbus_interface=PROPERTIES)
            sizes = [(int(width), int(height), len(pixels)) for width, height, pixels in pixmaps]
            assert len(sizes) == 1 and sizes[0][0] >= 22, sizes
            assert all(size == width * height * 4 for width, height, size in sizes), sizes
            if x11:
                command('hide')
                desktop(wait, visible=False, tray=True)
                mapped(False)
                item.Activate(0, 0, dbus_interface='org.kde.StatusNotifierItem')
                desktop(wait, visible=True, tray=True)
                mapped(True)
            write_codex(home, now, 2, codex)
            choose(bus, service, 'Refresh Now')
            wait(event='render', tokens=490)
            if x11:
                # An entry for a page also brings the window back.
                command('hide')
                desktop(wait, visible=False, tray=True)
                choose(bus, service, 'Dashboard')
                desktop(wait, visible=True, tray=True)
            if x11:
                command('hide')
                desktop(wait, visible=False, tray=True)
            host = dbus.Interface(bus.get_object(WATCHER, '/StatusNotifierWatcher'), WATCHER)
            host.TestSetHostRegistered(False)
            desktop(wait, visible=True, tray=False)
            mapped(True)
            host.TestSetHostRegistered(True)
            desktop(wait, visible=True, tray=True)
            if x11:
                command('hide')
                desktop(wait, visible=False, tray=True)
        desktop(wait, visible=True, tray=False)
        mapped(True)
        with watcher(True) as service:
            desktop(wait, visible=True, tray=True)
            check_launch(command, wait, entry, exe)
            choose(bus, service, 'Home')
            choose(bus, service, 'Quit Token Monitor')

    (root / 'tokscale').symlink_to(copy)
    with running(exe, None, env, root / 'bare-scanner.log', scanner=Path('tokscale')) as (command, wait):
        desktop(wait, backend=backend, visible=True)
        wait(event='render', tokens=490)
    return {'backend': backend, 'tray_registered': True, 'watcher_loss_recovered': True,
            'x11_hide_verified': x11, 'tray_refresh_tokens': 490,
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
