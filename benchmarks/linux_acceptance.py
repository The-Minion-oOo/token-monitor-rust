"""Replay a packaged desktop in Xfce and in Sway with their real tray panels."""

import argparse
from contextlib import contextmanager, ExitStack, suppress
from datetime import datetime, timezone
import json
import os
from pathlib import Path
import select
import signal
import subprocess
import sys
import tempfile
import time
from urllib.parse import quote

import dbus
from dbus.bus import BusConnection

from headless_agent import write_claude, write_codex
from linux_desktop import isolated_env
from linux_tray import PROPERTIES, WATCHER, choose, wait_x11_map
from native_desktop import running


APP_ID = 'token-monitor-rust'
ITEM = 'org.kde.StatusNotifierItem'
XFCE_PANEL = '''<channel name="xfce4-panel" version="1.0">
  <property name="configver" type="int" value="2"/>
  <property name="panels" type="array">
    <value type="int" value="1"/>
    <property name="panel-1" type="empty">
      <property name="position" type="string" value="p=6;x=0;y=0"/>
      <property name="size" type="uint" value="32"/>
      <property name="length" type="uint" value="100"/>
      <property name="plugin-ids" type="array"><value type="int" value="1"/></property>
    </property>
  </property>
  <property name="plugins" type="empty">
    <property name="plugin-1" type="string" value="systray">
      <property name="hide-new-items" type="bool" value="false"/>
    </property>
  </property>
</channel>
'''


@contextmanager
def desktop_process(args, env, log_path, *, pass_fds=()):
    with log_path.open('w', encoding='utf-8') as log, subprocess.Popen(
            args, env=env, stdout=log, stderr=subprocess.STDOUT,
            start_new_session=True, pass_fds=pass_fds) as process:
        try:
            yield process
        except Exception:
            print(log_path.read_text(encoding='utf-8', errors='replace')[-3000:], file=sys.stderr)
            raise
        finally:
            with suppress(ProcessLookupError):
                os.killpg(process.pid, signal.SIGTERM)
            try:
                process.wait(timeout=4)
            except subprocess.TimeoutExpired:
                with suppress(ProcessLookupError):
                    os.killpg(process.pid, signal.SIGKILL)
                process.wait(timeout=4)


def until(label, check):
    deadline = time.monotonic() + 18
    while time.monotonic() < deadline:
        result = check()
        if result:
            return result
        time.sleep(0.15)
    raise AssertionError(f'Desktop did not report {label}')


def read_command(env, *args, check=True):
    completed = subprocess.run(args, env=env, text=True, capture_output=True, check=check, timeout=5)
    return completed.stdout if completed.returncode == 0 else ''


def start_xvfb(root, env, stack):
    read_fd, write_fd = os.pipe()
    with os.fdopen(read_fd, encoding='ascii') as number:
        try:
            args = ['Xvfb', '-displayfd', str(write_fd), '-screen', '0', '1280x800x24', '-nolisten', 'tcp']
            stack.enter_context(desktop_process(args, env, root / 'xvfb.log', pass_fds=(write_fd,)))
        finally:
            os.close(write_fd)
        if not select.select([number], [], [], 12)[0]:
            raise TimeoutError('Xvfb did not report its display')
        display = number.readline().strip()
    if not display.isdecimal():
        raise RuntimeError('Xvfb did not start a private X11 display')
    env['DISPLAY'] = f':{display}'


def configure_desktop(root, backend, env, stack):
    if backend == 'x11':
        config = Path(env['XDG_CONFIG_HOME']) / 'xfce4/xfconf/xfce-perchannel-xml/xfce4-panel.xml'
        config.parent.mkdir(parents=True, exist_ok=True)
        with config.open('x', encoding='utf-8') as stream:
            stream.write(XFCE_PANEL)
        stack.enter_context(desktop_process(['xfwm4', '--compositor=off', '--sm-client-disable'],
                                             env, root / 'xfwm4.log'))
        until('Xfce window manager', lambda: 'window id # 0x' in read_command(
            env, 'xprop', '-root', '_NET_SUPPORTING_WM_CHECK', check=False))
        return ['xfce4-panel', '--sm-client-disable']

    runtime = Path(env['XDG_RUNTIME_DIR'])
    sway = root / 'sway.conf'
    sway.write_text('xwayland disable\noutput * mode 1280x800\nworkspace 1\n', encoding='utf-8')
    compositor = stack.enter_context(desktop_process(['sway', '-c', str(sway)], env, root / 'sway.log'))
    ipc = runtime / f'sway-ipc.{os.getuid()}.{compositor.pid}.sock'
    until('Sway IPC socket', ipc.is_socket)
    socket = until('Wayland socket', lambda: next((path for path in runtime.glob('wayland-*') if path.is_socket()), None))
    env.update(SWAYSOCK=str(ipc), WAYLAND_DISPLAY=socket.name, GDK_BACKEND='wayland')
    bar = root / 'waybar.json'
    bar.write_text(json.dumps({'layer': 'top', 'modules-right': ['tray'], 'tray': {'icon-size': 18}}), encoding='utf-8')
    style = root / 'waybar.css'
    style.write_text('#tray { padding: 2px; }\n', encoding='utf-8')
    return ['waybar', '-l', 'trace', '-c', str(bar), '-s', str(style)]


def registered_item(bus):
    try:
        watcher = bus.get_object(WATCHER, '/StatusNotifierWatcher', introspect=False)
        prop = dbus.Interface(watcher, PROPERTIES)
        if not prop.Get(WATCHER, 'IsStatusNotifierHostRegistered', timeout=2):
            return None
        for name in prop.Get(WATCHER, 'RegisteredStatusNotifierItems', timeout=2):
            service, separator, path = str(name).partition('/')
            item = bus.get_object(service, separator + path if separator else '/StatusNotifierItem',
                                  introspect=False)
            properties = dbus.Interface(item, PROPERTIES)
            if properties.Get(ITEM, 'Id', timeout=2) == APP_ID:
                assert len(properties.Get(ITEM, 'IconPixmap', timeout=2)) > 0
                assert properties.Get(ITEM, 'Menu', timeout=2) == '/MenuBar'
                return service
    except dbus.DBusException:
        return None
    return None


def sway_window(env):
    tree = json.loads(read_command(env, 'swaymsg', '-r', '-t', 'get_tree'))
    nodes = [tree]
    while nodes:
        node = nodes.pop()
        if node.get('app_id') == APP_ID:
            return node
        nodes.extend(node.get('nodes', []) + node.get('floating_nodes', []))
    return {}


def waybar_loaded_icon(log_path):
    log = log_path.read_text(encoding='utf-8', errors='replace')
    return ('Invalid Status Notifier Item' not in log and '.IconPixmap = ' in log
            and any('.Id = ' in line and APP_ID in line for line in log.splitlines()))


def check_fullscreen(env, backend, initial):
    if backend == 'x11':
        window = hex(initial['window_id'])
        assert '_NET_WM_STATE_FULLSCREEN' not in read_command(env, 'xprop', '-id', window, '_NET_WM_STATE')
        for enable in (True, False):
            action = 'add' if enable else 'remove'
            read_command(env, 'wmctrl', '-i', '-r', window, '-b', f'{action},fullscreen')
            until(f'X11 fullscreen {enable}', lambda: ('_NET_WM_STATE_FULLSCREEN' in read_command(
                env, 'xprop', '-id', window, '_NET_WM_STATE')) == enable)
        return

    window = until('managed Wayland window', lambda: sway_window(env))
    assert window['fullscreen_mode'] == 0
    for enable in (True, False):
        action = 'enable' if enable else 'disable'
        command = f'[con_id={window["id"]}] fullscreen {action}'
        assert json.loads(read_command(env, 'swaymsg', '-r', command))[0]['success']
        until(f'Wayland fullscreen {enable}', lambda: sway_window(env).get('fullscreen_mode') == int(enable))


def replay(image, backend, root, env, bus):
    home = Path(env['HOME'])
    x11 = backend == 'x11'
    now = datetime.now(timezone.utc)
    codex = write_codex(home, now, 1)
    write_claude(home, now)
    with ExitStack() as stack:
        panel = configure_desktop(root, backend, env, stack)
        with running(image, None, env, root / 'app.log', launch_args=('--appimage-extract-and-run',),
                     stop_by_command=False) as (command, wait):
            initial = wait(event='desktop', backend=backend, visible=True, tray=False)
            wait(event='render', tokens=350)

            def wait_window(x11_visible):
                if x11:
                    wait_x11_map(initial['window_id'], x11_visible, env)
                else:
                    until('visible Wayland window', lambda: sway_window(env).get('visible') is True)

            panel_log = root / 'panel.log'
            with desktop_process(panel, env, panel_log):
                service = until('tray item in the desktop panel', lambda: registered_item(bus))
                wait(event='desktop', tray=True)
                if x11:
                    until('item known by the Xfce panel', lambda: APP_ID in read_command(
                        env, 'xfconf-query', '-c', 'xfce4-panel', '-p', '/plugins/plugin-1/known-items', check=False))
                else:
                    until('icon loaded by Waybar', lambda: waybar_loaded_icon(panel_log))

                check_fullscreen(env, backend, initial)
                if x11:
                    command('hide')
                    wait(event='desktop', visible=False, tray=True)
                    wait_window(False)
                    choose(bus, service, 'Home')
                    wait(event='desktop', visible=True, tray=True)
                    wait_window(True)
                write_codex(home, now, 2, codex)
                choose(bus, service, 'Refresh Now')
                wait(event='render', tokens=490)
                if x11:
                    # An entry for a page also brings the window back.
                    command('hide')
                    wait(event='desktop', visible=False, tray=True)
                    choose(bus, service, 'Dashboard')
                    wait(event='desktop', visible=True, tray=True)
                    command('hide')
                    wait(event='desktop', visible=False, tray=True)
                    wait_window(False)

            wait(event='desktop', visible=True, tray=False)
            wait_window(True)
            with desktop_process(panel, env, root / 'panel-restart.log'):
                service = until('tray item after panel restart', lambda: registered_item(bus))
                wait(event='desktop', tray=True, visible=True)
                choose(bus, service, 'Home')
                choose(bus, service, 'Quit Token Monitor')
    return {'backend': backend, 'desktop': 'Xfce' if x11 else 'Sway and Waybar',
            'fullscreen_verified': True, 'real_tray_host': True, 'tray_reconnected': True,
            'x11_hide_and_restore': x11,
            'tokens_after_tray_refresh': 490, 'tray_quit_verified': True}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--image', type=Path, required=True)
    parser.add_argument('--backend', choices=['x11', 'wayland'], required=True)
    args = parser.parse_args()
    if not __debug__:
        parser.error('Run with assertions enabled')
    image = args.image.resolve(strict=True)
    with tempfile.TemporaryDirectory(prefix='token-monitor-linux-desktop-') as directory:
        root = Path(directory)
        env = isolated_env(root)
        runtime = root / 'runtime'
        runtime.mkdir(mode=0o700)
        env.update(XDG_RUNTIME_DIR=str(runtime), XDG_SESSION_TYPE=args.backend, TMPDIR=str(runtime))
        for key in ('DBUS_SESSION_BUS_ADDRESS', 'DBUS_SESSION_BUS_PID', 'DISPLAY', 'XAUTHORITY', 'APPIMAGE', 'APPDIR',
                    'TARGET_APPIMAGE', 'APPIMAGE_EXTRACT_AND_RUN', 'NO_CLEANUP', 'WAYLAND_DISPLAY',
                    'WAYLAND_SOCKET', 'SWAYSOCK'):
            env.pop(key, None)
        if args.backend == 'wayland':
            env.update(WLR_BACKENDS='headless', WLR_HEADLESS_OUTPUTS='1', WLR_RENDERER='pixman',
                       WLR_LIBINPUT_NO_DEVICES='1', XDG_CURRENT_DESKTOP='sway')
        else:
            env.update(GDK_BACKEND='x11', XDG_CURRENT_DESKTOP='XFCE')
        socket = runtime / 'session-bus'
        address = f'unix:path={quote(str(socket))}'
        with ExitStack() as session:
            if args.backend == 'x11':
                start_xvfb(root, env, session)
            session.enter_context(desktop_process(['dbus-daemon', '--session', '--nofork', f'--address={address}'],
                                                  env, root / 'dbus.log'))
            until('private session bus', socket.is_socket)
            env['DBUS_SESSION_BUS_ADDRESS'] = address
            bus = BusConnection(address)
            try:
                print(json.dumps(replay(image, args.backend, root, env, bus)))
            finally:
                bus.close()


def deadline_expired(_signal, _frame):
    raise TimeoutError('The Linux desktop replay did not finish')


if __name__ == '__main__':
    signal.signal(signal.SIGALRM, deadline_expired)
    signal.alarm(180)
    try:
        main()
    finally:
        signal.alarm(0)
