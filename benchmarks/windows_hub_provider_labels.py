"""Replay shared account labels and order for two generated Ark plans."""

import argparse
from datetime import datetime, timedelta, timezone
import json
from pathlib import Path
import platform
import subprocess
import tempfile
import time

from windows_activity import run_app
from windows_baseline import RenderEvents, repeat_until, roots_and_settings, send_command
from windows_database_sources import SCANNER_SHA256
from windows_desktop_hub_client import sha
from windows_hub_codex_labels import HubFixture
from windows_saved_hubs import after_event, quit_client, saved


def fixture_keys(reference, viewer):
    program = """
const { hashKey } = require(process.argv[1]);
const viewer = JSON.parse(process.argv[2]);
const keys = ['coding-plan', 'agent-plan'].map((product) =>
  hashKey('volcengine', 'arkcli', viewer.account_id, viewer.user_id, viewer.region, product));
console.log(JSON.stringify(keys));
"""
    return json.loads(subprocess.check_output(
        ['node', '-e', program, str(reference / 'src/shared/hashKey.js'), json.dumps(viewer)],
        encoding='utf-8', timeout=10,
    ))


def replay(args, root, mode, fixture, keys):
    hub = HubFixture(args, root / 'hub', mode)
    client_root = root / 'client'
    _, env = roots_and_settings(client_root)
    launch = [str(args.exe), '--benchmark', '--scanner', str(args.scanner)]
    journal = Path(env['TOKSCALE_CONFIG_DIR']).with_name('usage') / 'hub-account-label-edits.json'
    coding, agent = keys
    untouched = {'labels': {'fixture-other-account': 'Other workspace'}, 'order': []}

    def hub_value(order):
        return {
            'notion': untouched,
            'volcengine': {'labels': {coding: 'Coding workspace', agent: 'Agent workspace'}, 'order': order},
        }

    def load_cards(client, events, labels):
        mark = time.perf_counter()
        send_command(client, 'tool-accounts ' + json.dumps(fixture))
        after_event(events, mark, 'toolaccountcards', {'cards': labels})

    def first(client):
        events = RenderEvents(client)
        with hub.running():
            hub.write(hub_value([agent, coding]))
            mark, _, _ = saved(client, events, 'save', id=None, name='Shared accounts',
                                address=hub.address, secret=hub.secret)
            after_event(events, mark, 'hubclient', {'status': 'connected', 'profile': 1})
            load_cards(client, events, ['Agent workspace', 'Coding workspace'])
            subprocess.run(launch, env=env, stdin=subprocess.DEVNULL, capture_output=True,
                           timeout=5, check=True)

            mark = time.perf_counter()
            hub.write(hub_value([coding, agent]))
            after_event(events, mark, 'toolaccountcards', {'cards': ['Coding workspace', 'Agent workspace']})
            mark = time.perf_counter()
        after_event(events, mark, 'hubclient', {'status': 'reconnecting', 'profile': 1})
        mark = time.perf_counter()
        send_command(client, 'hub-tool-label ' + json.dumps([2, 'Agent desktop']))
        after_event(events, mark, 'hubaccountlabel', {'status': 'queued'})
        raw = journal.read_text(encoding='utf-8')
        assert 'volcengine/' + agent in raw
        for private in (fixture['viewer']['account_id'], fixture['viewer']['user_id'], hub.secret, hub.address):
            assert private not in raw
        quit_client(client)

    def restarted(client):
        events = RenderEvents(client)
        def saved_label():
            document = hub.document()
            return document if document['value']['volcengine']['labels'][agent] == 'Agent desktop' else None

        document = repeat_until(saved_label, 'the scoped offline label', client, timeout=30)
        assert document['value']['notion'] == untouched
        assert document['value']['volcengine']['labels'][coding] == 'Coding workspace'
        assert document['value']['volcengine']['order'] == [coding, agent]
        assert 'codex' not in document['value']
        load_cards(client, events, ['Coding workspace', 'Agent desktop'])
        quit_client(client)

    run_app(client_root, env, launch, first, rust=True)
    with hub.running():
        run_app(client_root, env, launch, restarted, rust=True)
    return {'stock_keys_matched': True, 'live_plan_order_applied': True,
            'scoped_label_replayed_after_restart': True, 'other_provider_preserved': True,
            'shared_profile_has_one_writer': True}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for option in ('exe', 'scanner', 'reference', 'output'):
        parser.add_argument(f'--{option}', type=Path, required=True)
    if not __debug__:
        parser.error('Run with Python assertions enabled')
    args = parser.parse_args()
    for option in ('exe', 'scanner', 'reference'):
        setattr(args, option, getattr(args, option).resolve(strict=True))
    assert sha(args.scanner) == SCANNER_SHA256
    fixtures = Path(__file__).with_name('cloud_quota_fixtures.json')
    fixture = json.loads(fixtures.read_text(encoding='utf-8'))['volcengine']
    reset = datetime.now(timezone.utc) + timedelta(days=1)
    for item in fixture['items']:
        for period in item['periods']:
            if 'reset_at' in period:
                period['reset_at'] = reset.isoformat()
    keys = fixture_keys(args.reference, fixture['viewer'])
    with tempfile.TemporaryDirectory(prefix='token-monitor-provider-labels-') as temp:
        root = Path(temp)
        results = {mode: replay(args, root / mode, mode, fixture, keys) for mode in ('rust', 'javis')}
    assert results['rust'] == results['javis']
    proof = {**results, 'app_exe_sha256': sha(args.exe), 'scanner_sha256': sha(args.scanner),
             'reference_hub_sha256': sha(args.reference / 'src/hub/server.js'),
             'windows_build': platform.version()}
    args.output.write_text(json.dumps(proof, indent=2) + '\n', encoding='utf-8')
    print(json.dumps(results))


if __name__ == '__main__':
    main()
