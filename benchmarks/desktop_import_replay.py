"""Check Token Monitor migration with generated profiles and the pinned archive reader."""

import argparse
from datetime import date, timedelta
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile

from native_desktop import isolated_usage_profile, running


def write(path, value):
    path.write_text(json.dumps(value), encoding='utf-8')


def read(path):
    return json.loads(path.read_text(encoding='utf-8'))


def day(tokens):
    return {'observations': [{'client': 'codex', 'modelId': 'fixture', 'tokens': tokens}]}


def reference_counts(source, archive, today):
    js = """
const fs = require('node:fs');
const { graphFromDailyHistoryArchive } = require(process.argv[1]);
const archive = JSON.parse(fs.readFileSync(process.argv[2], 'utf8'));
const result = graphFromDailyHistoryArchive([], archive, {
  timeZone: archive.activeCalendar, todayKey: process.argv[3]
});
console.log(JSON.stringify(Object.fromEntries(result.contributions.map(day => [
  day.date, day.clients.reduce((sum, row) => sum +
    Object.values(row.tokens).reduce((total, value) => total + value, 0), 0)
]))));
"""
    script = source / 'src/shared/dailyHistoryArchive.js'
    return json.loads(subprocess.check_output(
        ['node', '-e', js, str(script), str(archive), today.isoformat()], encoding='utf-8', timeout=20,
    ))


def migration(exe, scanner, source, root, native):
    settings = root / 'source settings'
    archive = root / 'source archive'
    for folder in (settings, archive):
        folder.mkdir()
    canary = 'private-fixture-canary'
    source_settings = settings / 'settings.json'
    write(source_settings, {
        'language': 'pt-BR', 'textSize': 'larger', 'zoomFactor': 1.25,
        'apiKey': canary, 'hubSecret': canary, 'customCollectionPath': canary,
    })
    write(settings / 'credentials.json', {'token': canary})
    today = date.today()
    a, b, c, d, e = ((today - timedelta(days=offset)).isoformat() for offset in (5, 4, 3, 2, 1))
    legacy = archive / 'daily-history-archive.json'
    write(legacy, {'version': 1, 'days': {a: day(4), b: day(5)}, 'liveDays': {b: day(6)}})
    destination = root / 'imported profile'
    active = root / 'existing rust profile'
    active.mkdir()
    write(active / 'settings.json', {'retained': 349})
    inputs = [str(settings), str(archive)]
    source_snapshot = {p: p.read_bytes() for p in settings.iterdir()}

    def command(args, succeeds=True):
        reply = subprocess.run([str(exe), *args], capture_output=True, encoding='utf-8', timeout=30)
        assert canary not in reply.stdout + reply.stderr
        assert (reply.returncode == 0) == succeeds, (reply.stdout, reply.stderr)
        return json.loads(reply.stdout) if succeeds else None

    legacy_result = command(['--preview-import', *inputs])
    assert legacy_result == {
        'imported': False, 'language': 'pt-BR', 'textSize': 'larger', 'zoom': 125, 'days': {a: 4, b: 6},
    }
    if source:
        assert legacy_result['days'] == reference_counts(source, legacy, today)
    assert not destination.exists()

    modern = archive / 'daily-history-calendars.json'
    write(modern, {
        'version': 1, 'activeCalendar': 'UTC', 'selectedCalendars': {b: 'America/New_York'},
        'days': {a: {}, b: day(10), c: day(20)},
        'calendars': {
            'UTC': {'since': c, 'days': {a: day(12), c: day(30), d: day(40), e: {'activeTimeMs': 4}},
                    'liveDays': {c: day(36), d: day(35)}},
            'America/New_York': {'since': a, 'days': {b: day(26), c: day(100)}},
        },
    })
    expected = {a: 12, b: 26, c: 36, d: 40, e: 0}
    modern_result = command(['--preview-import', *inputs])
    assert modern_result['days'] == expected
    if source:
        assert reference_counts(source, modern, today) == expected
    saved_archive = modern.read_bytes()
    assert not destination.exists()
    assert command(['--import-profile', *inputs, str(destination)]) == dict(modern_result, imported=True)
    profile_data = destination / 'usage' if os.name == 'nt' else destination
    assert read(profile_data / 'imported-usage.json') == {'days': expected}
    assert read(profile_data / 'desktop-language.json') == {'language': 'pt-BR'}
    appearance = profile_data / ('settings.json' if sys.platform.startswith('linux') else 'appearance.json')
    expected_appearance = {'zoom': 125}
    if os.name == 'nt':
        expected_appearance['textSize'] = 'larger'
    assert read(appearance) == expected_appearance
    assert set(p.name for p in profile_data.iterdir()) == {'imported-usage.json', 'desktop-language.json', appearance.name}
    for path in profile_data.iterdir():
        assert canary.encode() not in path.read_bytes()

    command(['--import-profile', *inputs, str(destination)], succeeds=False)
    command(['--import-profile', *inputs, str(settings / 'child')], succeeds=False)
    assert read(active / 'settings.json') == {'retained': 349}
    assert all(path.read_bytes() == before for path, before in source_snapshot.items())
    assert modern.read_bytes() == saved_archive
    assert not (settings / 'child').exists()
    write(modern, {'version': 999, 'days': {a: day(5000)}})
    command(['--preview-import', *inputs], succeeds=False)
    write(modern, {'version': 1, 'selectedCalendars': {a: 'Unknown/Zone'}, 'days': {a: day(5000)}})
    command(['--preview-import', *inputs], succeeds=False)
    modern.write_bytes(saved_archive)
    if native:
        isolated, env, _, _ = isolated_usage_profile(root)
        with running(exe, destination, env, root / 'app.log', scanner=scanner) as (send, wait):
            if os.name == 'nt':
                send('show')
                wait(event='appearance', total=350, text_size='larger', zoom=125)
            elif sys.platform == 'darwin':
                wait(page='Home', tokens=350, zoom=125, login_changes_allowed=False)
            else:
                wait(page='Home', tokens=350, settings={'zoom': 125})
        assert not any(isolated.iterdir())
        assert read(profile_data / 'imported-usage.json') == {'days': expected}
        assert read(profile_data / 'desktop-language.json') == {'language': 'pt-BR'}
    return {'legacy_days': len(legacy_result['days']), 'calendar_days': len(expected),
            'private_fields_excluded': True, 'source_preserved': True,
            'existing_destination_rejected': True, 'opened_separate_profile': native}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--exe', type=Path, required=True)
    parser.add_argument('--scanner', type=Path)
    parser.add_argument('--reference', type=Path)
    parser.add_argument('--native', action='store_true')
    args = parser.parse_args()
    if not __debug__:
        parser.error('Run with assertions enabled')
    with tempfile.TemporaryDirectory(prefix='token-monitor-migration-') as folder:
        print(json.dumps(migration(
            args.exe.resolve(strict=True),
            args.scanner.resolve(strict=True) if args.scanner else None,
            args.reference.resolve(strict=True) if args.reference else None,
            Path(folder),
            args.native,
        )))


if __name__ == '__main__':
    main()
