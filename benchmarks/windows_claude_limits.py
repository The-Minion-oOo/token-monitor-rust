"""Compare Claude Code status line readings with the pinned Javis quota mapper."""

import argparse
from datetime import datetime, timedelta, timezone
import hashlib
import json
from pathlib import Path
from queue import Empty
import subprocess
import tempfile
import time

from windows_activity import run_app
from windows_baseline import RenderEvents, roots_and_settings, send_command


def show_reset(seconds):
    minutes = int((seconds - time.time()) / 60 + 0.5)
    if minutes >= 1440:
        return f'Reset {minutes // 1440}d {minutes % 1440 // 60}h'
    return f'Reset {minutes // 60}h {minutes % 60}m' if minutes >= 60 else f'Reset {minutes}m'


def compare(mapper, values):
    script = """
const fs = require('node:fs');
const {mapClaudeUsageToProvider} = require(process.argv[1]);
const { windows } = mapClaudeUsageToProvider(JSON.parse(fs.readFileSync(0, 'utf8')));
console.log(JSON.stringify(windows.map(({kind, usedPercent, resetsAt}) =>
  ({kind, usedPercent, resetsAt}))));
"""
    usage = {name: {'utilization': row['used_percentage'],
                    'resets_at': datetime.fromtimestamp(row['resets_at'], timezone.utc).isoformat()}
             for name, row in values.items()}
    result = subprocess.run(['node', '-e', script, str(mapper)], input=json.dumps(usage),
                            capture_output=True, text=True, check=True, timeout=10)
    return json.loads(result.stdout)


def check(exe, scanner, mapper, root):
    _, env = roots_and_settings(root)
    claudedir = Path(env['CLAUDE_CONFIG_DIR'])
    snapshot = claudedir / 'token-monitor-rust-limits.json'
    examples = ('five_hour', 'seven_day')
    future = int(time.time()) + 3600
    windows = {'five_hour': {'used_percentage': 12, 'resets_at': future},
               'seven_day': {'used_percentage': 34.5, 'resets_at': future + 86400}}

    def write(values, environment=env, *, powershell=False):
        command = [exe, '--claude-statusline']
        if powershell:
            quoted = str(exe).replace("'", "''")
            command = ['powershell.exe', '-NoProfile', '-Command',
                       f"& '{quoted}' --claude-statusline; exit $LASTEXITCODE"]
        result = subprocess.run(command, env=environment,
                                input=json.dumps({'rate_limits': values, 'transcript_path': 'ignored'}),
                                encoding='utf-8', capture_output=True, timeout=10, check=True)
        return result.stdout.strip()

    def collect(process):
        events = RenderEvents(process)
        samples = []

        def expect(status, rows):
            start = time.perf_counter()
            send_command(process, 'claude-limits')
            end = start + 15
            while time.perf_counter() < end:
                try:
                    item = events.events.get(timeout=max(0.01, end - time.perf_counter()))
                except Empty:
                    break
                if isinstance(item, Exception):
                    raise item
                at, event = item
                if (at >= start and event.get('event') == 'claudelimits'
                        and event.get('status') == status and event.get('rows') == rows()):
                    samples.append({'status': status, 'rows': event['rows'], 'refresh_ms': round((at-start)*1000, 1)})
                    return
            raise AssertionError((status, rows()))

        both = lambda: ['Session', '88% left', show_reset(future),
                        'Weekly', '66% left', show_reset(future + 86400)]
        expect('unavailable', list)
        display = write(windows, powershell=True)
        assert display == 'Claude Code 5h 88.0% left · 7d 65.5% left', display
        saved = json.loads(snapshot.read_text(encoding='utf-8'))
        assert set(saved) == {'checked', *examples}
        assert all(saved[key] == windows[key] for key in examples)
        reference = compare(mapper, windows)
        assert [row['kind'] for row in reference] == ['session', 'weekly']
        for row, expected in zip(reference, windows.values(), strict=True):
            assert row['usedPercent'] == expected['used_percentage']
            assert datetime.fromisoformat(row['resetsAt']).timestamp() == expected['resets_at']
        expect('current', both)

        alternate = root / 'alternate-claude-config'
        write({'five_hour': {'used_percentage': 99, 'resets_at': future}},
              {**env, 'CLAUDE_CONFIG_DIR': str(alternate)})
        assert json.loads(snapshot.read_text(encoding='utf-8')) == saved
        assert json.loads((alternate / snapshot.name).read_text())['five_hour']['used_percentage'] == 99

        write({'five_hour': {'used_percentage': 101, 'resets_at': future},
               'seven_day': windows['seven_day']})
        expect('current', lambda: ['Weekly', '66% left', show_reset(future + 86400)])
        write({'five_hour': {'used_percentage': 100, 'resets_at': int(time.time()) - 1}})
        expect('current', lambda: ['Session', '—', 'Reset now'])

        saved['checked'] = (datetime.now(timezone.utc) - timedelta(minutes=6)).isoformat()
        snapshot.write_text(json.dumps(saved), encoding='utf-8')
        expect('stale', both)
        write(None)
        assert json.loads(snapshot.read_text(encoding='utf-8')) == saved
        snapshot.unlink()
        write(None)
        expect('empty', list)
        send_command(process, 'quit')
        assert process.wait(timeout=10) == 0
        return {'reference': reference, 'input': windows, 'rust_scenarios': samples,
                'profile_isolation': True, 'status_line': display}

    return run_app(root, env, [exe, '--benchmark', '--scanner', scanner], collect, rust=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--exe', type=Path, required=True)
    parser.add_argument('--scanner', type=Path, required=True)
    parser.add_argument('--javis', type=Path, required=True, help='Extracted Javis v0.108.0 source')
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    exe = args.exe.resolve(strict=True)
    scanner = args.scanner.resolve(strict=True)
    mapper = (args.javis / 'src/shared/providers/claude/limits.js').resolve(strict=True)
    with tempfile.TemporaryDirectory(prefix='token-monitor-claude-limits-') as directory:
        result = check(exe, scanner, mapper, Path(directory))
    for key, file in [('exe_sha256', exe), ('reference_mapper_sha256', mapper)]:
        with file.open('rb') as stream:
            result[key] = hashlib.file_digest(stream, 'sha256').hexdigest()
    args.output.write_text(json.dumps(result, ensure_ascii=False, indent=2) + '\n', encoding='utf-8')
    print(f"Verified {len(result['rust_scenarios'])} Windows screen states and both reference quota windows.")


if __name__ == '__main__':
    main()
