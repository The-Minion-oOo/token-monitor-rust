
"""Replay named fixed-range pages with the pinned Node sender and reader."""

import argparse
import json
import os
from pathlib import Path
import platform
import secrets
import subprocess
import tempfile

from windows_baseline import port_for_run, roots_and_settings
from windows_database_sources import SCANNER_SHA256
from windows_desktop_hub_client import JAVIS_HUB, command, host, ready, sha


def replay(args, directory, mode):
    port, secret = port_for_run(), secrets.token_urlsafe(24)
    if mode == 'rust':
        _, env = roots_and_settings(directory)
        env['TOKEN_MONITOR_RUST_HUB_SECRET'] = secret
        argv = command(args.exe, args.scanner, port) + ['--hub-session-titles']
    else:
        directory.mkdir()
        env = dict(os.environ, TOKEN_MONITOR_SECRET=secret)
        source = JAVIS_HUB.replace('dataFile: state', 'dataFile: state, syncSessionTitles: true')
        argv = ['node', '-e', source, str(args.reference), str(port), str(directory / 'devices.json'), '0']
    address = f'http://127.0.0.1:{port}'
    with host(argv, directory, env) as process:
        ready(port, secret, 0, f'{mode} fixed-range Hub', process)
        fixture = Path(__file__).with_name(
            'hub_daily_ranges_reference.cjs' if args.daily else 'hub_fixed_ranges_reference.cjs')
        command_line = ['node', str(fixture), str(args.reference), mode]
        test = subprocess.run(command_line, input=json.dumps({'base': address, 'secret': secret}),
                              capture_output=True, text=True, timeout=60)
        if test.returncode:
            raise RuntimeError(f'{mode} replay failed: {test.stderr.strip()}')
        return json.loads(test.stdout)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    if not __debug__:
        parser.error('Run with Python assertions enabled')
    parser.add_argument('--daily', action='store_true', help='Run the 31-day interoperability replay')
    for option in ('exe', 'scanner', 'reference', 'output'):
        parser.add_argument(f'--{option}', type=Path, required=True)
    args = parser.parse_args()
    for option in ('exe', 'scanner', 'reference'):
        setattr(args, option, getattr(args, option).resolve(strict=True))
    assert sha(args.scanner) == SCANNER_SHA256
    with tempfile.TemporaryDirectory(prefix='token-monitor-fixed-range-pages-') as directory:
        root = Path(directory)
        rust = replay(args, root / 'rust', 'rust')
        javis = replay(args, root / 'javis', 'javis')
    assert rust == javis
    result = {'rust': rust, 'javis': javis, 'app_exe_sha256': sha(args.exe),
              'scanner_sha256': sha(args.scanner), 'windows_build': platform.version(),
              'reference_client_sha256': sha(args.reference / 'src/shared/fixedRangeClient.js'),
              'reference_hub_sha256': sha(args.reference / 'src/hub/server.js')}
    output = json.dumps(result, indent=2) + '\n'
    args.output.write_text(output, encoding='utf-8')
    print(output, end='')


if __name__ == '__main__':
    main()
