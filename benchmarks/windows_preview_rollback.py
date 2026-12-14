"""Rehearse a portable Windows upgrade and restore with generated usage."""

import argparse
from datetime import datetime, timedelta
import json
from pathlib import Path
import shutil
import subprocess
import tempfile
import uuid
from zipfile import ZipFile

from windows_baseline import claude_turn, json_lines, roots_and_settings, write_fixture
from windows_installation import SCANNER_SHA256, digest, matches
from windows_preview_upgrade import app, capture


PREVIEW_4_SOURCE_ZIP = '9785095026af1f55602e7acc1130a002174402f896bbe967a75995e9b95abe43'
PREVIEW_4_SOURCE_EXE = '29b21c1a5c64d11f1c52f7a9dd46987997bbe9918ad28e9c21cd736714a77120'
BINARIES = ('token-monitor-rust.exe', 'tokscale.exe')


def sidecar(archive):
    return archive.with_name(archive.name + '.sha256')


def package(archive, destination, *, previous=False):
    if not matches(archive, sidecar(archive)):
        raise ValueError('Archive checksum mismatch')
    if previous and digest(archive) != PREVIEW_4_SOURCE_ZIP:
        raise ValueError('Expected the verified Preview 4 source build')
    with ZipFile(archive) as bundle:
        members = bundle.namelist()
        for name in BINARIES:
            if members.count(name) != 1:
                raise ValueError('Unexpected desktop or scanner entries')
            bundle.extract(name, destination)
    exe = destination / BINARIES[0]
    if digest(destination / BINARIES[1]) != SCANNER_SHA256:
        raise ValueError('Packaged scanner hash did not match the reference')
    if previous and digest(exe) != PREVIEW_4_SOURCE_EXE:
        raise ValueError('Preview 4 executable hash mismatch')
    return exe


def inventory(folder):
    return {path.relative_to(folder): digest(path) for path in folder.rglob('*') if path.is_file()}


def move(source, target, root):
    assert source.resolve().is_relative_to(root)
    assert target.resolve().is_relative_to(root)
    assert not target.exists()
    source.rename(target)


def failed_update(archive, env, root):
    folder = root / 'failed update'
    folder.mkdir()
    altered = folder / archive.name
    shutil.copyfile(archive, altered)
    shutil.copyfile(sidecar(archive), sidecar(altered))
    with altered.open('r+b') as stream:
        stream.seek(3)
        first = stream.read(1)[0]
        stream.seek(3)
        stream.write(bytes([first ^ 1]))
    rejected = folder / 'rejected'
    try:
        package(altered, rejected)
    except ValueError as error:
        assert str(error) == 'Archive checksum mismatch'
    else:
        raise AssertionError('Modified package was accepted')
    assert not rejected.exists()

    broken = folder / BINARIES[0]
    broken.write_bytes(b'generated invalid Windows executable')
    try:
        subprocess.run([str(broken), '--benchmark'], env=env, cwd=root, timeout=10, check=True)
    except OSError as error:
        assert error.winerror in (193, 216), error
    else:
        raise AssertionError('The invalid executable started')


def verify(previous, current, root):
    old = package(previous, root / 'previous build', previous=True)
    new = package(current, root / 'current build')
    old_digest, current_digest = digest(old), digest(new)
    if old_digest == current_digest:
        raise ValueError('The two Windows executables are identical')
    _, env = roots_and_settings(root)
    profile = Path(env['LOCALAPPDATA']) / 'TokenMonitorRust'
    seed = Path(env.pop('TOKSCALE_CONFIG_DIR'))
    scanner_cache = profile / 'tokscale'
    profile.mkdir()
    move(seed, scanner_cache, root)
    _, active, session, _ = write_fixture(root, 'small')
    now = datetime.now().astimezone()
    yesterday = now - timedelta(days=1)
    old_session = str(uuid.uuid4())
    retired = active.with_name(f'{old_session}.jsonl')
    json_lines(retired, [claude_turn(yesterday, old_session, 1)])

    with app(old, env, root) as events:
        before = capture(events, now, 350)
    usage = profile / 'usage'
    assert list(usage.glob(f'history-v1-*/{yesterday.date().isoformat()}.json'))
    backup = root / 'stopped profile backup'
    shutil.copytree(profile, backup)
    saved = inventory(backup)
    assert saved and saved == inventory(profile)

    failed_update(current, env, root)
    assert saved == inventory(profile)
    move(retired, root / 'retired usage.jsonl', root)
    move(scanner_cache, root / 'retired scanner cache', root)
    json_lines(active, [claude_turn(now, session, 2)], 'a')
    with app(new, env, root) as events:
        upgraded = capture(events, now, 560)

    kept = profile.with_name('TokenMonitorRust after upgrade')
    move(profile, kept, root)
    kept_files = inventory(kept)
    pending = profile.with_name('TokenMonitorRust restore pending')
    shutil.copytree(backup, pending)
    assert inventory(pending) == saved
    move(pending, profile, root)
    assert inventory(profile) == saved
    move(scanner_cache, root / 'backup scanner cache', root)
    with app(old, env, root) as events:
        rolled_back = capture(events, now, 560)

    move(profile, root / 'tested rollback profile', root)
    with app(new, env, root) as events:
        clean = capture(events, now, 560, yesterday=0)
    move(profile, root / 'clean control profile', root)
    assert inventory(kept) == kept_files
    move(kept, profile, root)
    with app(new, env, root) as events:
        reopened = capture(events, now, 560)
    assert datetime.now().date() == now.date(), 'Local calendar date changed'
    return {
        'previous_exe_sha256': old_digest, 'current_exe_sha256': current_digest,
        'modified_zip_rejected': True, 'invalid_launch_preserved_profile': True,
        'restored_backup_verified': True, 'old': before, 'upgraded': upgraded,
        'rolled_back': rolled_back, 'reopened_upgrade': reopened, 'clean_control': clean,
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('previous', type=Path)
    parser.add_argument('current', type=Path)
    args = parser.parse_args()
    if not __debug__:
        parser.error('Run with assertions enabled')
    with tempfile.TemporaryDirectory(prefix='Token Monitor Rollback ') as folder:
        print(json.dumps(verify(args.previous.resolve(strict=True), args.current.resolve(strict=True),
                                Path(folder).resolve(strict=True)), indent=2))


if __name__ == '__main__':
    main()
