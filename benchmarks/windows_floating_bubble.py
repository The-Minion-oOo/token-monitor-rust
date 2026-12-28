"""Replay the Windows floating bubble with isolated Codex and Claude Code logs."""

import argparse
from datetime import datetime, timedelta
from decimal import Decimal
import json
import os
from pathlib import Path
import tempfile

from windows_activity import run_app
from windows_baseline import RenderEvents, claude_turn, json_lines, roots_and_settings, send_command
from windows_edge_dock import wait_event
from windows_model_pricing import fixture, settings
from windows_scheduled_exports import append_turn
from windows_session_search import SCANNER_SHA, digest


def run_case(root, command, display_count, position, show_tokens, period=None, show_cost=False):
    prior, yesterday = fixture(root)
    profile, env = roots_and_settings(root)
    settings(root, profile, True)
    path = root / 'usage/floating-bubble.json'
    layout = {'enabled': True, 'showTokens': show_tokens, 'position': position}
    expected_period = (period or 'today') if show_tokens or show_cost else None
    initial_tokens = 400
    initial_cost = Decimal('0.003')
    added_cost = Decimal('0.00176')
    if period is not None:
        layout['period'] = period
        now = datetime.now().astimezone()
        earlier = now.replace(day=1, hour=12) - timedelta(days=1)
        session = 'e6f68695-6d3d-4a23-bf44-aab04bdd7cd3'
        archive = prior.parent.with_name('previous-month') / f'{session}.jsonl'
        record = claude_turn(earlier, session, 1)
        if show_cost:
            record['message']['usage'] = json.loads(prior.read_text(encoding='utf-8'))['message']['usage']
        json_lines(archive, [record])
        if period == 'month' and (now.year, now.month) == (yesterday.year, yesterday.month):
            initial_tokens += 260
            initial_cost += added_cost
        if period == 'allTime':
            initial_tokens += 520 if show_cost else 470
            initial_cost += 2 * added_cost
    if show_cost:
        layout['content'] = 'both' if show_tokens else 'cost'
    path.write_text(json.dumps(layout), encoding='utf-8')

    def matches_readout(event, updated):
        legacy_period = expected_period if period is None else None
        tokens = initial_tokens + (260 if updated else 0)
        cost = initial_cost + (added_cost if updated else 0)
        compact = str(tokens) if tokens < 1000 else f'{tokens / 1000:.1f}K'
        paired = not (show_tokens and show_cost) or event.get('label') == f'{compact} · ${cost:.2f}'
        return (
            paired
            and event['show_tokens'] == show_tokens
            and event.get('show_cost', False) == show_cost
            and event.get('period', legacy_period) == expected_period
            and event['tokens'] == (tokens if show_tokens else None)
            and event.get('cost') == (f'${cost:.2f}' if show_cost else None)
        )

    actual = []
    for change_usage in (True, False):
        def capture(process):
            observed = {}
            events = RenderEvents(process)
            while 'initial' not in observed or 'placement' not in observed or 'visible' not in observed:
                event = wait_event(process, events, None, lambda _: True)
                match event['event']:
                    case 'bubbleplacement':
                        observed['placement'] = event
                    case 'bubblevisibility' if event['visible']:
                        observed['visible'] = event
                    case 'bubblereadout' if matches_readout(event, not change_usage):
                        observed['initial'] = event
            placed = observed['placement']
            assert placed['displays'] == display_count and observed['visible']['focus_preserved'], observed
            assert placed['primary'] == (position is None or display_count == 1), placed
            x, y, width, height = placed['bounds']
            work_x, work_y, work_width, work_height = placed.get('placement_area', placed['work_area'])
            dpi = placed['dpi']
            base_width = ((78 if show_tokens or show_cost else 34) * dpi + 48) // 96
            assert height == (34 * dpi + 48) // 96, placed
            assert (width >= base_width if show_cost else width == base_width), placed
            assert work_x <= x <= work_x + work_width - width and work_y <= y <= work_y + work_height - height
            if position is None or display_count == 1:
                assert x + width == work_x + work_width
            if change_usage:
                if show_cost:
                    send_command(process, 'overview')
                    wait_event(
                        process, events, 'bubblereadout',
                        lambda event: event.get('show_cost') and event.get('cost') is None
                        and (not show_tokens or event.get('label', '').endswith(' · —')),
                    )
                    observed['costAfterTodayRefresh'] = wait_event(
                        process, events, 'bubblereadout',
                        lambda event: matches_readout(event, False),
                    )
                send_command(process, 'hide')
                wait_event(process, events, 'hidden', lambda _: True)
                append_turn(prior)
                if show_tokens or show_cost:
                    observed['updatedWhileHomeHidden'] = wait_event(
                        process, events, 'bubblereadout',
                        lambda event: matches_readout(event, True),
                    )
            send_command(process, 'quit')
            assert process.wait(timeout=12) == 0
            return observed

        actual.append(run_app(root, env, command, capture, True))
        assert json.loads(path.read_text(encoding='utf-8')) == layout
    if not show_cost:
        assert actual[0]['placement'] == actual[1]['placement'], actual
    return {'savedSpecificDisplay': position is not None, 'launch': actual[0], 'relaunch': actual[1]}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--display-count', type=int, choices=(1, 2), required=True)
    parser.add_argument('--secondary-display', default=r'\\.\DISPLAY2')
    parser.add_argument('--exe', type=Path, default=Path('target/release/token-monitor-rust.exe'))
    parser.add_argument('--reference-install', type=Path)
    parser.add_argument('--scanner-sha256', default=SCANNER_SHA)
    parser.add_argument('--token-periods', action='store_true')
    parser.add_argument('--cost-periods', action='store_true')
    parser.add_argument('--combined-periods', action='store_true')
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    install = args.reference_install or Path(os.environ['LOCALAPPDATA']) / 'Programs/token-monitor'
    scanner, = (install / 'resources/app.asar.unpacked').rglob('tokscale.exe')
    scanner_sha = digest(scanner)
    if scanner_sha != args.scanner_sha256:
        raise RuntimeError('Tokscale differs from the pinned Windows baseline')
    app = args.exe.resolve(strict=True)
    command = [str(app), '--benchmark', '--scanner', str(scanner)]
    with tempfile.TemporaryDirectory(prefix='token-monitor-bubble-') as folder:
        root = Path(folder)
        cases = [
            run_case(root / 'default', command, args.display_count, None, False),
            run_case(root / 'saved', command, args.display_count,
                     {'display': args.secondary_display, 'x': 250, 'y': 750}, True),
        ]
        if args.token_periods:
            cases.extend(
                run_case(root / period, command, args.display_count, None, True, period)
                for period in ('month', 'allTime')
            )
        if args.cost_periods:
            cases.extend(
                run_case(root / f'cost-{period}', command, args.display_count, None, False, period, show_cost=True)
                for period in ('today', 'month', 'allTime')
            )
        if args.combined_periods:
            cases.extend(
                run_case(root / f'both-{period}', command, args.display_count, None, True, period, show_cost=True)
                for period in ('today', 'month', 'allTime')
            )
    result = {'appSha256': digest(app), 'scannerSha256': scanner_sha, 'displayCount': args.display_count, 'cases': cases}
    args.output.write_text(json.dumps(result, indent=2) + '\n', encoding='utf-8')


if __name__ == '__main__':
    main()
