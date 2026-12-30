"""Replay an isolated Linux desktop session on the selected display backend."""

import argparse
import ctypes
from datetime import datetime, timedelta, timezone
import json
import os
from pathlib import Path
import shutil
import struct
import subprocess
import tempfile
import time
import zlib

from headless_agent import write_claude, write_codex
from native_desktop import running


def isolated_env(root):
    home = root / 'home'
    return dict(os.environ, HOME=str(home), CODEX_HOME=str(home / '.codex'),
                CLAUDE_CONFIG_DIR=str(home / '.claude'), TZ='UTC',
                PATH=str(root) + os.pathsep + os.environ.get('PATH', ''),
                TOKSCALE_PRICING_CACHE_ONLY='1',
                XDG_CONFIG_HOME=str(root / 'config'), XDG_DATA_HOME=str(root / 'data'),
                XDG_STATE_HOME=str(root / 'state'), XDG_CACHE_HOME=str(root / 'cache'))


def picture(command, wait, backend, name, kind='capture'):
    """Saves the app's own frame beside the package, where the workflow keeps it."""
    folder = os.environ.get('RUNNER_TEMP')
    if folder is None:
        return
    folder = Path(folder) / 'linux-dist' / 'pictures'
    folder.mkdir(parents=True, exist_ok=True)
    path = folder / f'{backend}-{name}.png'
    path.unlink(missing_ok=True)
    command(f'{kind} {path}')
    size = wait(event='captured')['size']
    assert size and min(size) >= 200 and path.stat().st_size > 2000, (name, size)


def small_windows(exe, scanner, backend, env, root):
    """Opens the Edge Dock and the floating bubble, which need X11."""
    if backend != 'x11':
        return
    profile = root / 'small windows'
    settings = profile / 'usage'
    settings.mkdir(parents=True)
    for name, saved in (('edge-dock.json', {'enabled': True, 'mode': 'always'}),
                        ('floating-bubble.json', {'enabled': True})):
        (settings / name).write_text(json.dumps(saved), encoding='utf-8')
    with running(exe, profile, env, root / 'small-windows.log', scanner=scanner) as (command, wait):
        wait(event='render', tokens=630)
        time.sleep(3)
        screen(backend, 'small-windows')
        titles = subprocess.run(['xwininfo', '-root', '-tree'], text=True, capture_output=True, check=True).stdout
        for title in ('Token Monitor Edge Dock', 'Token Monitor Floating Bubble'):
            line = next((line for line in titles.splitlines() if title in line), None)
            assert line, (title, titles)
            window = line.split()[0]
            shown = subprocess.run(['xwininfo', '-id', window], text=True, capture_output=True, check=True).stdout
            assert 'Map State: IsViewable' in shown and 'Depth: 32' in shown, shown


class XImage(ctypes.Structure):
    _fields_ = [(name, ctypes.c_int) for name in ('width', 'height', 'xoffset', 'format')] + [
        ('data', ctypes.POINTER(ctypes.c_ubyte))] + [(name, ctypes.c_int) for name in (
            'byte_order', 'bitmap_unit', 'bitmap_bit_order', 'bitmap_pad', 'depth', 'bytes_per_line',
            'bits_per_pixel')]


def screen(backend, name):
    """Saves the whole X11 screen as a PNG file beside the package."""
    folder = os.environ.get('RUNNER_TEMP')
    if folder is None:
        return
    x11 = ctypes.CDLL('libX11.so.6')
    x11.XOpenDisplay.restype = ctypes.c_void_p
    x11.XDefaultRootWindow.restype = ctypes.c_ulong
    x11.XDefaultRootWindow.argtypes = [ctypes.c_void_p]
    x11.XGetImage.restype = ctypes.POINTER(XImage)
    x11.XGetImage.argtypes = [ctypes.c_void_p, ctypes.c_ulong, ctypes.c_int, ctypes.c_int, ctypes.c_uint,
                              ctypes.c_uint, ctypes.c_ulong, ctypes.c_int]
    display = x11.XOpenDisplay(None)
    assert display
    width, height = 1280, 800
    image = x11.XGetImage(display, x11.XDefaultRootWindow(display), 0, 0, width, height, 0xffffffff, 2).contents
    assert image.bits_per_pixel == 32
    raw = ctypes.string_at(image.data, image.bytes_per_line * height)
    rows = bytearray()
    for y in range(height):
        row = raw[y * image.bytes_per_line:][:width * 4]
        line = bytearray(width * 3)
        line[0::3], line[1::3], line[2::3] = row[2::4], row[1::4], row[0::4]
        rows += b'\0' + line

    def part(kind, data):
        return struct.pack('>I', len(data)) + kind + data + struct.pack('>I', zlib.crc32(kind + data))

    path = Path(folder) / 'linux-dist' / 'pictures' / f'{backend}-{name}.png'
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(b'\x89PNG\r\n\x1a\n' + part(b'IHDR', struct.pack('>IIBBBBB', width, height, 8, 2, 0, 0, 0))
                     + part(b'IDAT', zlib.compress(bytes(rows))) + part(b'IEND', b''))


def replay(exe, scanner, backend, root):
    env = isolated_env(root)
    home = Path(env['HOME'])
    profile = root / 'explicit-profile'
    default_cache = Path(env['XDG_STATE_HOME']) / 'token-monitor-rust' / 'tokscale'
    copy = Path(shutil.copy2(scanner, root / 'tokscale'))
    now = datetime.now(timezone.utc)
    codex = write_codex(home, now, 1)
    write_codex(home, now - timedelta(days=1), 1)
    write_claude(home, now)
    month = 490 if now.day > 1 else 350
    with running(exe, profile, env, root / 'desktop.log', scanner=copy) as (command, wait):
        wait(event='desktop', backend=backend, visible=True)
        wait.all({'event': 'render', 'tokens': 350}, {'event': 'history', 'yesterday': 140, 'month': month})
        picture(command, wait, backend, 'home')
        write_codex(home, now, 2, codex)
        command('refresh')
        wait(event='render', tokens=490)

        parked = copy.with_name('tokscale.disabled')
        copy.rename(parked)
        try:
            write_codex(home, now, 3, codex)
            command('refresh')
            # The total stays while nothing can count again.
            picture(command, wait, backend, 'home-without-scanner')
        finally:
            parked.rename(copy)
        command('refresh')
        wait(event='render', tokens=630)
        for page in ('sessions', 'tools', 'models', 'projects-today', 'activity', 'devices', 'trends',
                     'codex-limits', 'provider-status', 'subscriptions', 'plugins', 'settings-general',
                     'settings-main', 'settings-window', 'settings-tray', 'settings-appearance',
                     'settings-collection', 'settings-sync', 'settings-limits'):
            command(page)
            picture(command, wait, backend, page)
        command('dashboard-window')
        wait(event='separatedashboard', open=True, native=True)
        picture(command, wait, backend, 'dashboard', 'capture-dashboard')
        for page in ('subscriptions', 'trends'):
            command(f'dashboard-window-{page}')
            picture(command, wait, backend, f'dashboard-{page}', 'capture-dashboard')
        command('dashboard-window-close')

    assert (profile / 'tokscale').is_dir() and not default_cache.exists()
    with running(exe, None, env, root / 'restart.log') as (command, wait):
        wait(event='desktop', backend=backend, visible=True)
        wait(event='render', tokens=630)
    assert default_cache.is_dir()
    small_windows(exe, copy, backend, env, root)
    return {'backend': backend, 'today_first': 350, 'month_first': month, 'today_after_edits': 630,
            'every_page_drawn': True, 'separate_dashboard': True, 'restart_from_local_logs': True}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--exe', type=Path, required=True)
    parser.add_argument('--scanner', type=Path, required=True)
    parser.add_argument('--backend', choices=['x11', 'wayland'], required=True)
    args = parser.parse_args()
    if not __debug__:
        parser.error('Run with Python assertions enabled')
    with tempfile.TemporaryDirectory(prefix='token-monitor-linux-') as directory:
        result = replay(args.exe.resolve(strict=True), args.scanner.resolve(strict=True),
                        args.backend, Path(directory))
    print(json.dumps(result))


if __name__ == '__main__':
    main()
