"""Replay two independent Macs by delivering generated records between folders."""

import argparse
from datetime import datetime, timedelta, timezone
import json
import os
from pathlib import Path
import tempfile
import time

from headless_agent import write_claude, write_codex
from native_desktop import running


class Mac:
    def __init__(self, root):
        self.profile = root / 'profile'
        self.home = root / 'home'
        self.folder = self.profile / 'icloud-fixture'
        self.folder.mkdir(parents=True)
        self.records = self.folder / 'Token Monitor Rust' / 'sync-v1'
        self.env = dict(os.environ, HOME=str(self.home), CFFIXED_USER_HOME=str(self.home), TZ='UTC',
                        CODEX_HOME=str(self.home / '.codex'), CLAUDE_CONFIG_DIR=str(self.home / '.claude'))

    def own_record(self):
        record, = self.records.glob('device-*.json')
        return record


def deliver(destination, data):
    pending = destination.with_suffix('.pending')
    pending.write_bytes(data)
    pending.replace(destination)


def check_record(data):
    record = json.loads(data)
    assert set(record) == {'schemaVersion', 'writer', 'revision', 'updatedAt', 'usage'}
    assert set(record['usage']) == {'expires', 'totals'}
    assert len(record['usage']['totals']) == 3
    assert all(set(total) == {'tokens', 'estimatedUsd', 'unpricedTokens'} for total in record['usage']['totals'])
    return record


def check_totals(wait, today, month, all_time, devices, *, delayed=None, waiting=False):
    expected = {'enabled': True, 'ready': True, 'waiting': waiting, 'devices': devices,
                'totals': [str(today), str(month), str(all_time)]}
    if delayed is not None:
        expected['delayed'] = delayed
    return wait(icloud=expected)


def select_and_start(mac, command, wait):
    command('icloud-fixture')
    wait(icloud={'selected': True, 'enabled': False})
    assert not mac.records.exists()
    command('icloud-on')


def replay(exe, root):
    a, b = Mac(root / 'a'), Mac(root / 'b')
    now = datetime.now(timezone.utc)
    codex = write_codex(a.home, now, 1)
    write_codex(a.home, now - timedelta(days=1), 1)
    write_claude(a.home, now)
    write_claude(b.home, now)
    prior_month = 140 if now.day > 1 else 0
    with running(exe, a.profile, a.env, root / 'a.log') as (a_command, a_wait), \
            running(exe, b.profile, b.env, root / 'b.log') as (b_command, b_wait):
        off = {'selected': False, 'enabled': False}
        a_wait(tokens=350, stale=False, icloud=off)
        b_wait(tokens=210, stale=False, icloud=off)
        select_and_start(a, a_command, a_wait)
        select_and_start(b, b_command, b_wait)
        check_totals(a_wait, 350, 350 + prior_month, 490, 1)
        check_totals(b_wait, 210, 210, 210, 1)
        own_a, own_b = a.own_record(), b.own_record()
        into_a, into_b = a.records / own_b.name, b.records / own_a.name
        first_a = own_a.read_bytes()
        first = check_record(first_a)
        deliver(into_a, own_b.read_bytes())
        deliver(into_b, first_a)
        a_command('icloud-refresh')
        b_command('icloud-refresh')
        a_local = check_totals(a_wait, 560, 560 + prior_month, 700, 2)
        b_local = check_totals(b_wait, 560, 560 + prior_month, 700, 2)
        assert (a_local['tokens'], a_local['menu_title']) == (350, '350')
        assert (b_local['tokens'], b_local['menu_title']) == (210, '210')

        a_command('toggle')
        a_wait(visible=False)
        detached = a.folder.with_name('detached-fixture')
        a.folder.rename(detached)
        try:
            a_command('icloud-refresh')
            check_totals(a_wait, 560, 560 + prior_month, 700, 2, delayed=True, waiting=True)
            write_codex(a.home, now, 2, codex)
            a_command('refresh')
            check_totals(a_wait, 700, 700 + prior_month, 840, 2, delayed=True, waiting=True)
        finally:
            detached.rename(a.folder)
        a_command('icloud-refresh')
        check_totals(a_wait, 700, 700 + prior_month, 840, 2)
        # The app writes its file at most once a minute.
        deadline = time.monotonic() + 75
        while (updated := check_record(updated_a := own_a.read_bytes()))['revision'] <= first['revision']:
            assert time.monotonic() < deadline, 'the newest usage was not written'
            time.sleep(2)
            a_command('icloud-refresh')
        b_command('icloud-refresh')
        check_totals(b_wait, 560, 560 + prior_month, 700, 2)
        deliver(into_b, updated_a)
        b_command('icloud-refresh')
        check_totals(b_wait, 700, 700 + prior_month, 840, 2)

        duplicate = into_b.with_stem(into_b.stem + ' (conflicted copy)')
        deliver(into_b, first_a)
        deliver(duplicate, b'{partial')
        b_command('icloud-refresh')
        check_totals(b_wait, 700, 700 + prior_month, 840, 2, delayed=True)
        corrected = dict(first, revision=updated['revision'] + 1, updatedAt=updated['updatedAt'])
        deliver(into_b, updated_a)
        deliver(duplicate, json.dumps(corrected).encode())
        b_command('icloud-refresh')
        check_totals(b_wait, 560, 560 + prior_month, 700, 2)
        deliver(into_b, duplicate.read_bytes())
        duplicate.unlink()
        b_command('icloud-refresh')
        check_totals(b_wait, 560, 560 + prior_month, 700, 2, delayed=False)
        into_b.unlink()
        previous_b = own_b.read_bytes()

    with running(exe, b.profile, b.env, root / 'b-restart.log') as (command, wait):
        check_totals(wait, 560, 560 + prior_month, 700, 2, delayed=True)
        command('icloud-off')
        wait(icloud={'enabled': False, 'devices': 0})
        write_codex(b.home, now, 1)
        command('refresh')
        wait(tokens=350, icloud={'enabled': False, 'devices': 0})
        deliver(into_b, updated_a)
        command('icloud-refresh')
        wait(tokens=350, icloud={'enabled': False, 'devices': 0})
        assert own_b.read_bytes() == previous_b

    return {'independent_profiles': 2, 'first_combined_today': 560, 'updated_combined_today': 700,
            'retained_over_restart': True, 'delayed_delivery_verified': True, 'conflict_replay_verified': True,
            'folder_recovery_verified': True,
            'opt_out_verified': True, 'local_usage_unchanged': True}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--bundle', type=Path, required=True)
    args = parser.parse_args()
    if not __debug__:
        parser.error('Run with Python assertions enabled')
    exe = args.bundle.resolve(strict=True) / 'Contents/MacOS/token-monitor-rust'
    with tempfile.TemporaryDirectory(prefix='token-monitor-icloud-') as directory:
        print(json.dumps(replay(exe, Path(directory))))


if __name__ == '__main__':
    main()
