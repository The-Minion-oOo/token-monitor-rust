"""Verify a portable Windows ZIP in a generated per-user installation."""

import argparse
from hashlib import file_digest
import json
from pathlib import Path
import shutil
import subprocess
import tempfile
import time
from zipfile import ZipFile

from headless_agent import write_codex
from native_desktop import isolated_usage_profile, running


FILES = {
    'token-monitor-rust.exe', 'tokscale.exe', 'LICENSE', 'README.md', 'THIRD-PARTY-NOTICES.txt',
    'RUST-LIBRARY-NOTICES.html', 'licenses/Tokscale-LICENSE.txt',
}
OPTIONAL = {'TOKSCALE-RUST-LIBRARY-NOTICES.html'}
SCANNER_SHA256 = '063a436e8cdc7b62ca01fd0b33f9acf8e8a5886fcf46a0a3eff470c5ffb5cecd'


def digest(path):
    with path.open('rb') as stream:
        return file_digest(stream, 'sha256').hexdigest()


def matches(archive, sidecar):
    sha256, filename = sidecar.read_text(encoding='utf-8-sig').strip().split(maxsplit=1)
    return filename == archive.name and sha256 == digest(archive)


def replay(archive, sidecar, root, native):
    assert matches(archive, sidecar)
    altered = root / 'altered' / archive.name
    altered.parent.mkdir()
    shutil.copyfile(archive, altered)
    with altered.open('r+b') as stream:
        first_byte = stream.read(1)[0]
        stream.seek(0)
        stream.write(bytes([first_byte ^ 1]))
    assert not matches(altered, sidecar)

    _, env, stamp, generated_codex = isolated_usage_profile(root)
    env.pop('TOKSCALE_CONFIG_DIR')
    local = Path(env['LOCALAPPDATA'])
    installed = local / 'Programs' / 'Token Monitor Rust'
    with ZipFile(archive) as package:
        names = [member.filename for member in package.infolist() if not member.is_dir()]
        assert len(names) == len(set(names))
        assert FILES <= set(names) <= FILES | OPTIONAL
        for name in names:
            destination = installed / name
            destination.parent.mkdir(parents=True, exist_ok=True)
            with package.open(name) as src, destination.open('wb') as dst:
                shutil.copyfileobj(src, dst)
    exe = installed / 'token-monitor-rust.exe'
    assert digest(installed / 'tokscale.exe') == SCANNER_SHA256
    reset = int(time.time()) + 3600
    limits = {'five_hour': {'used_percentage': 12, 'resets_at': reset}}
    result = subprocess.run([str(exe), '--claude-statusline'], env=env, encoding='utf-8',
                            input=json.dumps({'rate_limits': limits}), capture_output=True,
                            timeout=15, check=True)
    assert result.stdout.strip() == 'Claude Code 5h 88.0% left'
    snapshot = Path(env['CLAUDE_CONFIG_DIR']) / 'token-monitor-rust-limits.json'
    assert json.loads(snapshot.read_text(encoding='utf-8'))['five_hour'] == limits['five_hour']
    if native:
        with running(exe, None, env, root / 'first.log') as (command, wait):
            command('show')
            wait(event='render', tokens=350)
            write_codex(Path(env['HOME']), stamp, 2, generated_codex)
            command('refresh')
            wait(event='render', tokens=490)
        usage = local / 'TokenMonitorRust' / 'usage'
        assert (usage / 'app.lock').is_file()
        moved = installed.with_name('Token Monitor Rust Reopened')
        installed.rename(moved)
        with running(moved / exe.name, None, env, root / 'reopened.log') as (command, wait):
            command('show')
            wait(event='render', tokens=490)
    return {'verified_archive': True, 'altered_archive_rejected': True, 'packaged_scanner': True,
            'installed_status_line': True, 'installed_window': native, 'reopened_after_move': native}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--archive', type=Path, required=True)
    parser.add_argument('--native', action='store_true')
    args = parser.parse_args()
    if not __debug__:
        parser.error('Run with assertions enabled')
    archive = args.archive.resolve(strict=True)
    sidecar = archive.with_name(archive.name + '.sha256')
    with tempfile.TemporaryDirectory(prefix='token-monitor-install-') as folder:
        print(json.dumps(replay(archive, sidecar, Path(folder), args.native)))


if __name__ == '__main__':
    main()
