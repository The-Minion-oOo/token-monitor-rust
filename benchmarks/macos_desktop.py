"""Check the native app bundle against isolated Codex and Claude Code logs."""

import argparse
from contextlib import contextmanager, suppress
from datetime import datetime, timedelta, timezone
import json
import os
from pathlib import Path
from queue import Empty, Queue
import shutil
import signal
import subprocess
import tempfile
from threading import Thread
import time

from headless_agent import write_claude, write_codex


def read_frames(process, frames):
    for line in process.stdout:
        if line.startswith('{'):
            frames.put(json.loads(line))
    frames.put(None)


def contains(actual, expected):
    if isinstance(expected, dict):
        return isinstance(actual, dict) and all(contains(actual.get(key), value) for key, value in expected.items())
    return actual == expected


@contextmanager
def running(exe, profile, env, log):
    with log.open('w+', encoding='utf-8') as errors, subprocess.Popen(
            [str(exe), '--benchmark', '--profile', str(profile)],
            env=env, text=True, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=errors,
            start_new_session=True) as process:
        frames = Queue()
        Thread(target=read_frames, args=(process, frames), daemon=True).start()

        def command(value):
            process.stdin.write(value + '\n')
            process.stdin.flush()

        def wait(**expected):
            deadline = time.monotonic() + 55
            last = None
            while time.monotonic() < deadline:
                try:
                    data = frames.get(timeout=max(0, deadline - time.monotonic()))
                except Empty:
                    break
                if data is None:
                    errors.seek(0)
                    raise RuntimeError(f'The native app exited early. {errors.read()[-2000:]}')
                if contains(data, expected):
                    return data
                last = data
            raise TimeoutError(f'Expected frame fields {expected}, last frame was {last}')

        try:
            yield command, wait
            command('quit')
            assert process.wait(timeout=12) == 0
        finally:
            if process.poll() is None:
                try:
                    command('quit')
                    process.wait(timeout=2)
                except (BrokenPipeError, subprocess.TimeoutExpired):
                    with suppress(ProcessLookupError):
                        os.killpg(process.pid, signal.SIGKILL)
                    process.wait(timeout=5)


def activity_row(path, kind, stamp=None, **fields):
    record = {'timestamp': (stamp or datetime.now(timezone.utc)).isoformat(),
              'type': 'response_item' if kind.startswith('function_call') else 'event_msg',
              'payload': {'type': kind, **fields}}
    with path.open('a', encoding='utf-8') as output:
        output.write(json.dumps(record) + '\n')


def check_accessible_button(control, label):
    accessibility = control['accessibility']
    assert accessibility['element'] and accessibility['enabled'], accessibility
    assert accessibility['role'] == 'AXButton' and accessibility['label'] == label, accessibility
    assert accessibility['frame']['width'] > 0 and accessibility['frame']['height'] > 0, accessibility


def notch_replay(home, identity, scanner, command, wait):
    primary, = (home / '.codex/sessions').rglob(f'*{identity}.jsonl')
    folder = primary.parent
    running = folder / 'rollout-benchmark-running.jsonl'
    waiting = folder / 'rollout-benchmark-waiting.jsonl'
    expired = folder / 'rollout-benchmark-expired.jsonl'
    activity_row(primary, 'task_complete')
    activity_row(expired, 'task_started', datetime.now(timezone.utc) - timedelta(minutes=11))
    activity_row(running, 'task_started')
    activity_row(waiting, 'task_started')
    activity_row(waiting, 'function_call', name='request_user_input', call_id='generated-input')
    command('notch-auto')
    active = {'running': 1, 'waiting': 1}
    panel = wait(notch_mode='auto', notch={'activity': active, 'pose': 'closed', 'visible': True, 'key_window': False})
    assert panel['notch']['frame']['width'] > 0 and panel['notch']['frame']['height'] > 0
    command('notch-pill')
    wait(notch_mode='pill', notch={'activity': active, 'attached': False, 'visible': True})
    command('notch-enter')
    wait(notch={'pose': 'peek', 'visible': True})
    command('notch-click')
    expanded = wait(notch={'pose': 'open', 'visible': True, 'key_window': False, 'today': 490})
    assert expanded['notch']['frame']['height'] > panel['notch']['frame']['height']
    disabled = scanner.with_name('tokscale.disabled')
    scanner.rename(disabled)
    try:
        command('refresh')
        wait(stale=True, notch={'pose': 'open', 'visible': True, 'today': None})
    finally:
        disabled.rename(scanner)
    command('refresh')
    wait(stale=False, notch={'pose': 'open', 'today': 490})
    command('notch-leave')
    closed = wait(notch={'pose': 'closed', 'visible': True})
    check_accessible_button(closed['notch'], 'Toggle Codex activity in the Notch Panel')
    command('notch-press')
    wait(notch={'pose': 'open', 'today': 490, 'key_window': False})
    time.sleep(0.25)
    command('today')
    wait(notch={'pose': 'open', 'today': 490})
    command('notch-press')
    wait(notch={'pose': 'closed', 'visible': True})
    command('toggle')
    wait(visible=False, notch={'activity': active, 'visible': True, 'key_window': False})
    activity_row(waiting, 'function_call_output', call_id='unrelated-result')
    running.unlink()
    wait(visible=False, notch={'activity': {'running': 0, 'waiting': 1}, 'visible': True})
    activity_row(waiting, 'function_call_output', call_id='generated-input')
    wait(visible=False, notch={'activity': {'running': 1, 'waiting': 0}, 'visible': True})
    activity_row(waiting, 'turn_aborted')
    wait(visible=False, notch={'activity': {'running': 0, 'waiting': 0}, 'visible': False, 'frame': None})


def edge_dock_replay(home, identity, stamp, scanner, command, wait):
    command('toggle')
    wait(visible=False)
    command('dock-test-display')
    command('dock-auto')
    handle = wait(dock_mode='autoHide', visible=False,
                  dock={'visible': True, 'expanded': False, 'preferred_display': True, 'key_window': False})
    assert handle['dock']['frame']['width'] == 10.0
    check_accessible_button(handle['dock'], 'Open Home from the Edge Dock')
    command('dock-press')
    wait(page='Home', visible=True, dock={'expanded': False, 'key_window': False})
    command('toggle')
    wait(visible=False, dock={'expanded': False})
    command('dock-enter')
    rail = wait(dock={'visible': True, 'expanded': True, 'today': 490, 'key_window': False})
    assert rail['dock']['frame']['width'] == 64.0
    command('dock-display-disconnected')
    primary = wait(dock={'preferred_display': False, 'expanded': True})
    assert primary['dock']['frame']['x'] > rail['dock']['frame']['x']
    command('dock-display-returned')
    returned = wait(dock={'preferred_display': True, 'expanded': True})
    assert returned['dock']['frame'] == rail['dock']['frame']
    command('dock-left')
    left = wait(dock_edge='left', dock={'expanded': True})
    assert left['dock']['frame']['x'] < returned['dock']['frame']['x']
    command('dock-leave')
    wait(dock={'visible': True, 'expanded': False})
    command('dock-fullscreen-mode')
    command('dock-fullscreen-off')
    wait(dock_mode='fullscreenAutoHide', dock={'fullscreen': False, 'expanded': True})
    command('dock-fullscreen-on')
    wait(dock={'fullscreen': True, 'visible': True, 'expanded': False})
    command('dock-enter')
    wait(dock={'fullscreen': True, 'expanded': True, 'key_window': False})

    command('dock-always')
    wait(dock_mode='always', dock={'expanded': True, 'today': 490})
    write_codex(home, stamp, 3, identity)
    command('refresh')
    wait(visible=False, dock={'expanded': True, 'today': 630})
    disabled = scanner.with_name('tokscale.disabled')
    scanner.rename(disabled)
    try:
        command('refresh')
        wait(stale=True, visible=False, dock={'expanded': True, 'today': None})
    finally:
        disabled.rename(scanner)
    command('refresh')
    wait(stale=False, visible=False, dock={'today': 630})
    command('dock-click')
    wait(page='Home', visible=True, dock={'today': 630, 'key_window': False})


def floating_surfaces_replay(home, identity, stamp, scanner, command, wait):
    def check_menu(frame):
        tokens, unpriced = frame['tokens'], frame['unpriced']
        if tokens and unpriced >= tokens:
            cost = '—'
        else:
            cost = f'${frame["cost"]:.2f}' + ('+' if unpriced else '')
        expected = f'{cost} · {tokens}'
        assert frame['menu_title'] == expected, (frame['menu_title'], expected, unpriced)

    command('bubble-on')
    icon = wait(visible=False, bubble_enabled=True,
                bubble={'visible': True, 'key_window': False, 'text': '◉'})
    assert icon['bubble']['frame']['width'] == 18.0
    check_accessible_button(icon['bubble'], 'Open Home from the floating bubble')
    command('bubble-today')
    initial = wait(visible=False, bubble={'text': '630', 'key_window': False})
    assert initial['bubble']['frame']['width'] == 78.0
    command('menu-all-time')
    command('all-time')
    totals = wait(period='All Time', tokens=770, visible=False)
    check_menu(totals)

    command('bubble-drag')
    during = wait(visible=False, bubble={'text': '630', 'moving': True})
    assert during['bubble']['frame']['x'] < initial['bubble']['frame']['x']
    command('bubble-drop')
    moved = wait(visible=False, bubble={'text': '630', 'moving': False})
    assert moved['bubble']['frame']['x'] < during['bubble']['frame']['x']

    write_codex(home, stamp, 4, identity)
    command('refresh')
    updated = wait(visible=False, tokens=910, stale=False, bubble={'text': '770'})
    check_menu(updated)
    disabled = scanner.with_name('tokscale.disabled')
    scanner.rename(disabled)
    try:
        command('refresh')
        wait(stale=True, visible=False, menu_title='— · —', bubble={'text': '—'})
    finally:
        disabled.rename(scanner)
    command('refresh')
    wait(stale=False, visible=False, menu_title=updated['menu_title'], bubble={'text': '770'})
    command('bubble-click')
    wait(page='Home', visible=True, bubble={'text': '770', 'key_window': False})
    command('toggle')
    wait(visible=False)
    command('bubble-press')
    wait(page='Home', visible=True, bubble={'text': '770', 'key_window': False})
    return moved['bubble']['frame'], updated['menu_title']


def replay(bundle, root):
    bundle = Path(shutil.copytree(bundle, root / 'Token Monitor Rust.app', symlinks=True))
    exe = bundle / 'Contents/MacOS/token-monitor-rust'
    scanner = bundle / 'Contents/Resources/tokscale'
    profile = root / 'profile'
    home = root / 'home'
    now = datetime.now(timezone.utc)
    codex = write_codex(home, now, 1)
    write_claude(home, now)
    write_codex(home, now - timedelta(days=1), 1)
    month_extra = 140 if now.day > 1 else 0
    env = dict(os.environ, HOME=str(home), CFFIXED_USER_HOME=str(home), TZ='UTC',
               CODEX_HOME=str(home / '.codex'), CLAUDE_CONFIG_DIR=str(home / '.claude'))
    with running(exe, profile, env, root / 'app.log') as (command, wait):
        initial = wait(page='Home', period='Today', tokens=350, visible=True, menu=True, stale=False)
        assert 0 < initial['cost'] < 0.01
        assert initial['window']['level'] == 3 and initial['window']['resizable']
        assert initial['notch_mode'] == 'off' and not initial['notch']['visible']
        assert initial['menu_title'] == '350' and not initial['bubble']['visible']
        command('dashboard')
        dashboard = wait(page='Dashboard', period='Today', tokens=350, visible=True, menu=True)
        assert dashboard['window']['level'] == 0 and dashboard['window']['movable']
        command('month')
        month = wait(page='Dashboard', period='This Month', tokens=350 + month_extra)
        command('all-time')
        wait(page='Dashboard', period='All Time', tokens=490)
        command('toggle')
        wait(visible=False, tokens=490)
        write_codex(home, now, 2, codex)
        command('refresh')
        wait(visible=False, tokens=630, stale=False)
        command('home')
        wait(page='Home', visible=True, period='All Time', tokens=630)

        parked = scanner.with_name('tokscale.disabled')
        scanner.rename(parked)
        try:
            command('refresh')
            wait(page='Home', visible=True, tokens=630, stale=True)
        finally:
            parked.rename(scanner)
        command('today')
        wait(page='Home', visible=True, period='Today', tokens=490, stale=True)
        command('refresh')
        wait(page='Home', visible=True, period='Today', tokens=490, stale=False)

        command('settings')
        settings = wait(page='Settings', visible=True)
        assert settings['login'] in ('off', 'unavailable', 'on', 'needsApproval')
        assert not settings['login_changes_allowed']
        command('theme-light')
        wait(page='Settings', theme='light')
        command('zoom-in')
        wait(page='Settings', zoom=110)
        command('zoom-reset')
        wait(page='Settings', zoom=100)
        command('zoom-in')
        wait(page='Settings', zoom=110)
        command('home-desktop')
        command('home')
        mode = wait(page='Home', visible=True)['window']
        assert (mode['level'], mode['movable'], mode['resizable']) == (0, False, False)
        command('dashboard-floating')
        command('dashboard')
        mode = wait(page='Dashboard', visible=True)['window']
        assert (mode['level'], mode['movable'], mode['resizable']) == (3, True, True)
        command('shortcut Command+Control+Shift+F8')
        shortcut = wait(page='Dashboard', shortcut_active=True, settings_error=False)['shortcut']
        assert isinstance(shortcut, int)
        command('shortcut-conflict Command+Control+Shift+F9')
        wait(shortcut=shortcut, settings_error=True)
        command(f'shortcut-press {shortcut}')
        wait(visible=False, shortcut=shortcut)
        command('dashboard')
        wait(page='Dashboard', visible=True, shortcut=shortcut)
        command('start-hidden')
        wait(start_hidden=True, shortcut=shortcut)
        notch_replay(home, codex, scanner, command, wait)

    with running(exe, profile, env, root / 'restart.log') as (command, wait):
        persisted = wait(page='Home', visible=False, tokens=490, zoom=110, theme='light', shortcut=shortcut)
        assert persisted['window']['level'] == 0 and not persisted['window']['resizable']
        assert not persisted['window']['visible']
        assert persisted['notch_mode'] == 'pill' and not persisted['notch']['visible']
        command('dashboard')
        persisted = wait(page='Dashboard', visible=True, tokens=490, settings_error=False)
        assert persisted['window']['level'] == 3
        command('clear-shortcut')
        wait(page='Dashboard', shortcut=None, settings_error=False)
        command('notch-off')
        wait(notch_mode='off', notch={'visible': False})
        edge_dock_replay(home, codex, now, scanner, command, wait)

    with running(exe, profile, env, root / 'dock-restart.log') as (command, wait):
        wait(visible=False, dock_mode='always', dock_edge='left',
             dock={'visible': True, 'expanded': True, 'today': 630, 'preferred_display': False})
        command('dock-off')
        wait(dock_mode='off', dock={'visible': False})
        bubble_frame, menu_title = floating_surfaces_replay(home, codex, now, scanner, command, wait)

    with running(exe, profile, env, root / 'floating-restart.log') as (command, wait):
        wait(visible=False, tokens=770, bubble_enabled=True, menu_title=menu_title,
             bubble={'visible': True, 'text': '770', 'frame': bubble_frame})
        command('menu-icon')
        wait(menu=True, menu_title='', bubble={'visible': True, 'text': '770'})
        command('bubble-off')
        wait(bubble_enabled=False, bubble={'visible': False}, menu=True, menu_title='')

    return {'today_first': initial['tokens'], 'month_first': month['tokens'], 'lifetime_first': 490,
            'today_after_edit': 490, 'lifetime_after_edit': 630, 'menu_created': True,
            'hidden_refresh': True, 'retained_on_failure': True, 'appearance_persisted': True,
            'shortcut_conflict_preserved_binding': True, 'login_status': settings['login'],
            'notch_activity_and_pill_verified': True, 'edge_dock_verified': True,
            'floating_surfaces_verified': True, 'accessible_controls_verified': True}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--bundle', type=Path, required=True)
    args = parser.parse_args()
    if not __debug__:
        parser.error('Run with Python assertions enabled')
    bundle = args.bundle.resolve(strict=True)
    with tempfile.TemporaryDirectory(prefix='token-monitor-macos-') as directory:
        result = replay(bundle, Path(directory))
    print(json.dumps(result))


if __name__ == '__main__':
    main()
