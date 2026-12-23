"""Run a full scan and clear retained usage in the Windows app with generated logs."""

import argparse
import json
from pathlib import Path
import tempfile

from native_desktop import isolated_usage_profile, running


def saved_tools(directory):
    """Return the tools with session usage in the saved days."""
    found = set()
    for path in directory.glob('history-v1-*/????-??-??.json'):
        found |= {tool for tool, day in json.loads(path.read_text(encoding='utf-8'))['value']['tools'].items()
                  if day['sessions']}
    return found


def replay(exe, scanner, root):
    directory, env, _, _ = isolated_usage_profile(root)
    settings = directory / 'collection.json'
    settings.write_text(json.dumps({'cadence': 'every30_minutes', 'catpaw': True}), encoding='utf-8')
    original = settings.read_bytes()
    # The app stays in the tray, so the replay does not take the keyboard focus.
    with running(exe, None, env, root / 'collection.log', launch_args=('--start-in-tray',),
                 scanner=scanner) as (command, wait):
        command('full-scan')
        first = wait(event='fullscan')
        before = saved_tools(directory)
        for log in (root / 'home/.codex').rglob('*.jsonl'):
            log.unlink()
        command('full-scan')
        second = wait(event='fullscan')
        retained = saved_tools(directory)
        command('clear-archive')
        cleared = wait(event='archivecleared')
        command('full-scan')
        third = wait(event='fullscan')
        after = saved_tools(directory)
    assert [event['outcome'] for event in (first, second, third)] == ['done'] * 3
    assert cleared['cleared'] is True
    assert before == retained == {'codex', 'claude'}, (before, retained)
    assert after == {'claude'}, after
    assert settings.read_bytes() == original
    return {'fullScans': 3, 'retainedAfterDeletion': sorted(retained), 'afterClear': sorted(after),
            'settingsUnchanged': True}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--exe', type=Path, required=True)
    parser.add_argument('--scanner', type=Path, required=True)
    args = parser.parse_args()
    if not __debug__:
        parser.error('Run with assertions enabled')
    exe, scanner = (path.resolve(strict=True) for path in (args.exe, args.scanner))
    with tempfile.TemporaryDirectory(prefix='token-monitor-collection-') as temp:
        print(json.dumps(replay(exe, scanner, Path(temp))))


if __name__ == '__main__':
    main()
