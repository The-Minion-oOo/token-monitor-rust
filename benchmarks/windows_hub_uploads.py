"""Exercise the pinned Javis producer against the Rust and Javis loopback Hubs."""

import argparse
import json
import os
from pathlib import Path
import platform
import secrets
import subprocess
import tempfile
from urllib.error import HTTPError, URLError

from windows_baseline import port_for_run, repeat_until, roots_and_settings, write_fixture
from windows_desktop_hub_client import JAVIS_HUB, command, host, ready, request, sha, today


REFERENCE_RUNNER = Path(__file__).with_name('hub_uploads_reference.cjs')


def replay(ref, port, secret):
    env = dict(os.environ, TOKEN_MONITOR_FIXTURE_UPLOAD_SECRET=secret)
    results = subprocess.run(['node', str(REFERENCE_RUNNER), str(ref), f'http://127.0.0.1:{port}'],
                             env=env, capture_output=True, text=True, timeout=45)
    if results.returncode:
        raise RuntimeError(results.stderr)
    return json.loads(results.stdout)


def check(args, root):
    rust_root = root / 'rust'
    _, rust_env = roots_and_settings(rust_root)
    _, _, _, expected = write_fixture(rust_root, 'small')
    rust_port, rust_secret = port_for_run(), secrets.token_urlsafe(24)
    rust_env['TOKEN_MONITOR_RUST_HUB_SECRET'] = rust_secret
    with host(command(args.exe, args.scanner, rust_port), rust_root, rust_env) as process:
        ready(rust_port, rust_secret, expected, 'Rust local usage', process)
        rust = replay(args.reference, rust_port, rust_secret)
        assert today(rust_port, rust_secret) == expected

    javis_root = root / 'javis'
    javis_root.mkdir()
    javis_port, javis_secret = port_for_run(), secrets.token_urlsafe(24)
    javis_env = dict(os.environ, TOKEN_MONITOR_SECRET=javis_secret)
    argv = ['node', '-e', JAVIS_HUB, str(args.reference), str(javis_port),
            str(javis_root / 'devices.json'), '0']

    def health():
        try:
            return request(javis_port, '/api/health', javis_secret)
        except (HTTPError, URLError, TimeoutError):
            return None

    with host(argv, javis_root, javis_env) as process:
        repeat_until(health, 'Javis Hub health', process, timeout=25)
        javis = replay(args.reference, javis_port, javis_secret)
    return {'rust_hub': rust, 'javis_node_hub': javis, 'rust_local_today': expected}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--exe', type=Path, required=True)
    parser.add_argument('--scanner', type=Path, required=True)
    parser.add_argument('--reference', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    for field in ('exe', 'scanner', 'reference'):
        setattr(args, field, getattr(args, field).resolve(strict=True))

    with tempfile.TemporaryDirectory(prefix='token-monitor-hub-uploads-') as directory:
        results = check(args, Path(directory))
    suites = [args.reference / name for name in ('tests/shared/uploadDelta.test.js',
                                                  'tests/hub/uploadDelta.test.js')]
    verification = subprocess.run(
        ['node', '--test', '--test-reporter=tap', *map(str, suites)],
        capture_output=True, text=True, check=True, timeout=30,
    )
    assert '# tests 20' in verification.stdout and '# pass 20' in verification.stdout
    results.update(
        windows_build=platform.version(),
        app_exe_sha256=sha(args.exe),
        scanner_sha256=sha(args.scanner),
        reference_producer_sha256=sha(args.reference / 'src/shared/syncPayload.js'),
        reference_hub_sha256=sha(args.reference / 'src/hub/server.js'),
        reference_tests_passed=20,
    )
    args.output.write_text(json.dumps(results, indent=2) + '\n', encoding='utf-8')
    print(json.dumps(results, indent=2))


if __name__ == '__main__':
    main()
