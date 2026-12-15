"""Replay a saved language choice on the native desktops."""

import argparse
import json
import os
from pathlib import Path
import subprocess
import tempfile

from native_desktop import isolated_usage_profile, running


DATES = {
    'en': 'March 4, 2026',
    'zh-TW': '2026年3月4日',
    'zh-CN': '2026年3月4日',
    'ko': '2026년 3월 4일',
    'ja': '2026年3月4日',
    'pt-BR': '4 de março de 2026',
    'es': '4 de marzo de 2026',
}


def compare_reference(source):
    node = """
const { LANGUAGE_OPTIONS } = require(process.argv[1]);
const date = new Date('2026-03-04T00:00:00Z');
const locales = LANGUAGE_OPTIONS.map(({value}) => value);
const dates = Object.fromEntries(locales.slice(1).map(tag => [tag,
  new Intl.DateTimeFormat(tag, { dateStyle: 'long', timeZone: 'UTC' }).format(date)
]));
console.log(JSON.stringify({locales, dates}));
"""
    reply = json.loads(subprocess.check_output(
        ['node', '-e', node, str(source / 'src/electron/renderer/i18n.js')],
        encoding='utf-8', timeout=10,
    ))
    assert reply['locales'] == ['auto', *DATES]
    assert reply['dates'] == DATES


def replay(exe, scanner, root):
    directory, env, _, _ = isolated_usage_profile(root)
    profile = None if os.name == 'nt' else directory
    if os.name == 'nt':
        env['TOKEN_MONITOR_BENCHMARK_VIEWPORT'] = '[100, 100, 340, 390]'
    saved = directory / 'desktop-language-fixture.json'

    def observe(wait, **fields):
        if os.name == 'nt':
            return wait(event='desktoplanguage', status=fields)['status']
        return wait(language=fields)['language']

    def expect(wait, tag):
        localized = tag in ('es', 'pt-BR')
        return observe(wait, choice=tag, active=tag, date=DATES[tag], glyphsReady=True,
                       controlsFit=True, count='1.234.567' if localized else '1,234,567',
                       value='0,000073' if localized else '0.000073')

    with running(exe, profile, env, root / 'language.log', scanner=scanner) as (command, wait):
        command('settings-general' if os.name == 'nt' else 'settings')
        expect(wait, 'en')
        for tag in DATES:
            if tag != 'en':
                command('language ' + tag)
                expect(wait, tag)
        assert json.loads(saved.read_text(encoding='utf-8'))['language'] == 'es'

    with running(exe, profile, env, root / 'restart.log', scanner=scanner) as (command, wait):
        command('settings-general' if os.name == 'nt' else 'settings')
        expect(wait, 'es')
        command('language en')
        expect(wait, 'en')
        assert not (directory / 'desktop-language.json').exists()
    return {'languages_replayed': list(DATES), 'restart_retained_language': True,
            'english_restored': True, 'language_picker_fits': True}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--exe', type=Path, required=True)
    parser.add_argument('--scanner', type=Path)
    parser.add_argument('--reference', type=Path)
    args = parser.parse_args()
    if not __debug__:
        parser.error('Run with assertions enabled')
    exe = args.exe.resolve(strict=True)
    scanner = args.scanner.resolve(strict=True) if args.scanner else None
    if args.reference:
        compare_reference(args.reference.resolve(strict=True))
    with tempfile.TemporaryDirectory(prefix='token-monitor-localization-') as temp:
        print(json.dumps(replay(exe, scanner, Path(temp))))


if __name__ == '__main__':
    main()
