"""Check the native app bundle against isolated Codex and Claude Code logs."""

import argparse
from datetime import datetime, timedelta, timezone
import json
import os
from pathlib import Path
import platform
import subprocess
import tempfile
import time

from headless_agent import write_claude, write_codex
from native_desktop import every_page, picture, pictures, running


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

    def notch(**expected):
        return wait.state('mac', notch=expected)['notch']

    activity_row(primary, 'task_complete')
    activity_row(expired, 'task_started', datetime.now(timezone.utc) - timedelta(minutes=11))
    activity_row(running, 'task_started')
    activity_row(waiting, 'task_started')
    activity_row(waiting, 'function_call', name='request_user_input', call_id='generated-input')
    active = {'running': 1, 'waiting': 1}
    command('notch-auto')
    panel = notch(activity=active, pose='closed', visible=True, key_window=False)
    assert panel['frame']['width'] > 0 and panel['frame']['height'] > 0
    command('notch-pill')
    wait.state('mac', notch_mode='pill', notch={'activity': active, 'attached': False, 'visible': True})
    command('notch-enter')
    notch(pose='peek', visible=True)
    command('notch-click')
    expanded = notch(pose='open', visible=True, key_window=False, today=490)
    assert expanded['frame']['height'] > panel['frame']['height']
    disabled = scanner.with_name('tokscale.disabled')
    scanner.rename(disabled)
    try:
        command('refresh')
        notch(pose='open', visible=True, today=None)
    finally:
        disabled.rename(scanner)
    command('refresh')
    notch(pose='open', today=490)
    command('notch-leave')
    closed = notch(pose='closed', visible=True)
    check_accessible_button(closed, 'Toggle Codex activity in the Notch Panel')
    command('notch-press')
    notch(pose='open', today=490, key_window=False)
    command('notch-press')
    notch(pose='closed', visible=True)
    # The panel stays while the window of the app is hidden.
    command('hide')
    wait(event='hidden')
    running.unlink()
    notch(activity={'running': 0, 'waiting': 1}, visible=True)
    activity_row(waiting, 'function_call_output', call_id='generated-input')
    notch(activity={'running': 1, 'waiting': 0}, visible=True)
    activity_row(waiting, 'turn_aborted')
    notch(activity={'running': 0, 'waiting': 0}, visible=False, frame=None)
    command('show')


def widget_snapshot(path, today, all_time, stale=False):
    deadline = time.monotonic() + 8
    while time.monotonic() < deadline:
        try:
            contents = path.read_bytes()
        except FileNotFoundError:
            if today is None:
                return None
        else:
            assert len(contents) <= 8192
            snapshot = json.loads(contents)
            if (snapshot['today']['combined']['tokens'], snapshot['allTime']['combined']['tokens'], snapshot['stale']) == (
                    str(today), str(all_time), stale):
                assert set(snapshot) == {'schemaVersion', 'updatedAt', 'day', 'stale', 'today', 'month', 'allTime'}
                assert snapshot['schemaVersion'] == 1
                for period in ('today', 'month', 'allTime'):
                    assert set(snapshot[period]) == {'combined', 'codex', 'claude'}
                    for total in snapshot[period].values():
                        assert set(total) == {'tokens', 'estimatedUsd', 'unpricedTokens'}
                return snapshot
        time.sleep(0.07)
    raise AssertionError('The widget did not receive its expected usage state')


def install(bundle, root):
    """Copies the app to where macOS expects one, and returns its program and its scanner."""
    applications = root / 'home/Applications'
    applications.mkdir(parents=True)
    installed = applications / 'Token Monitor Rust.app'
    subprocess.run(['ditto', str(bundle), str(installed)], check=True)
    subprocess.run(['codesign', '--verify', '--deep', '--strict', str(installed)], check=True)
    return installed / 'Contents/MacOS/token-monitor-rust', installed / 'Contents/Resources/tokscale'


def widgets_replay(root, widget_fixture, env, widget_file, month, command, wait):
    assert wait.state('mac', widgets_available=True, widget_sharing=False) and not widget_file.exists()
    command('widgets-on')
    wait.state('mac', widget_sharing=True)
    snapshot = widget_snapshot(widget_file, 350, 490)
    assert snapshot['today']['codex']['tokens'] == '140'
    assert snapshot['today']['claude']['tokens'] == '210'
    assert snapshot['month']['combined']['tokens'] == str(month)
    render_mode = '--render-quartz' if platform.machine() == 'x86_64' else '--render'
    result = subprocess.check_output([str(widget_fixture), str(widget_file), render_mode], env=env, text=True, timeout=30)
    sizes = 'small, medium, large'
    assert json.loads(result) == {'widgetSizesChecked': sizes, 'renderedWidgetSizes': sizes,
                                  'todayTokens': '350', 'allTimeTokens': '490'}


def small_windows(exe, env, root):
    """Opens the Edge Dock and the floating bubble."""
    profile = root / 'small windows'
    settings = profile / 'usage'
    settings.mkdir(parents=True)
    for name, saved in (('edge-dock.json', {'enabled': True, 'mode': 'always'}),
                        ('floating-bubble.json', {'enabled': True})):
        (settings / name).write_text(json.dumps(saved), encoding='utf-8')
    with running(exe, profile, env, root / 'small-windows.log') as (command, wait):
        wait.all({'event': 'render', 'tokens': 490}, {'event': 'dockvisibility', 'visible': True},
                 {'event': 'bubblevisibility', 'visible': True})
        time.sleep(3)
        folder = pictures()
        if folder is not None:
            subprocess.run(['screencapture', '-x', str(folder / 'small-windows.png')], check=False)


def replay(bundle, root, widget_fixture=None):
    exe, scanner = install(bundle, root)
    home, profile = root / 'home', root / 'profile'
    widget_file = profile / 'widget-fixture' / 'widget-usage.json'
    now = datetime.now(timezone.utc)
    codex = write_codex(home, now, 1)
    write_claude(home, now)
    write_codex(home, now - timedelta(days=1), 1)
    month = 490 if now.day > 1 else 350
    env = dict(os.environ, HOME=str(home), CFFIXED_USER_HOME=str(home), TZ='UTC', TOKSCALE_PRICING_CACHE_ONLY='1',
               CODEX_HOME=str(home / '.codex'), CLAUDE_CONFIG_DIR=str(home / '.claude'))
    with running(exe, profile, env, root / 'app.log') as (command, wait):
        wait.all({'event': 'desktop', 'backend': 'appkit', 'visible': True, 'tray': True},
                 {'event': 'render', 'tokens': 350},
                 {'event': 'history', 'yesterday': 140, 'month': month})
        picture(command, wait, 'home')
        if widget_fixture:
            widgets_replay(root, widget_fixture, env, widget_file, month, command, wait)
        write_codex(home, now, 2, codex)
        command('refresh')
        wait(event='render', tokens=490)
        parked = scanner.with_name('tokscale.disabled')
        if widget_fixture:
            widget_snapshot(widget_file, 490, 630)
            scanner.rename(parked)
            try:
                command('refresh')
                widget_snapshot(widget_file, 490, 630, stale=True)
            finally:
                parked.rename(scanner)
            command('refresh')
            widget_snapshot(widget_file, 490, 630)
        every_page(command, wait, '')
        notch_replay(home, codex, scanner, command, wait)

    with running(exe, profile, env, root / 'restart.log') as (command, wait):
        wait(event='render', tokens=490)
        wait.state('mac', notch_mode='pill', widget_sharing=bool(widget_fixture))
        if widget_fixture:
            widget_snapshot(widget_file, 490, 630)
            widget_file.rename(root / 'retained-widget-fixture.json')
            widget_file.mkdir()
            try:
                command('widgets-off')
                wait.state('mac', widget_sharing=False, widget_error=True)
            finally:
                widget_file.rmdir()
            wait.state('mac', widget_sharing=False, widget_error=False)
            widget_snapshot(widget_file, None, None)
        command('notch-off')
        wait.state('mac', notch_mode='off', notch={'visible': False})

    # Without a profile of its own the app opens in the usual folder of this generated home.
    usual = home / 'Library/Application Support/Token Monitor Rust'
    assert not usual.exists()
    with running(exe, None, env, root / 'usual.log') as (command, wait):
        wait(event='render', tokens=490)
    assert (usual / 'tokscale').is_dir()
    small_windows(exe, env, root)
    return {'today_first': 350, 'month_first': month, 'today_after_edit': 490, 'every_page_drawn': True,
            'separate_dashboard': True, 'notch_activity_and_pill_verified': True,
            'accessible_controls_verified': True, 'widget_retention_and_opt_out_verified': bool(widget_fixture)}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--bundle', type=Path, required=True)
    parser.add_argument('--widget-fixture', type=Path)
    args = parser.parse_args()
    if not __debug__:
        parser.error('Run with Python assertions enabled')
    bundle = args.bundle.resolve(strict=True)
    widget_fixture = args.widget_fixture.resolve(strict=True) if args.widget_fixture else None
    with tempfile.TemporaryDirectory(prefix='token-monitor-macos-') as directory:
        result = replay(bundle, Path(directory), widget_fixture)
    print(json.dumps(result))


if __name__ == '__main__':
    main()
