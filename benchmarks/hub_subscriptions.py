"""Share subscriptions between two Javis clients through the standalone Rust Hub."""

import argparse
import os
from pathlib import Path
import secrets
import subprocess
import tempfile

from standalone_hub import HOST, request, service

RUNNER = Path(__file__).with_name('hub_subscriptions_reference.cjs')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--exe', type=Path, required=True)
    parser.add_argument('--reference', type=Path, required=True, help='Javis v0.113.0 source')
    args = parser.parse_args()
    if not __debug__:
        parser.error('Run with Python assertions enabled')
    exe, reference = args.exe.resolve(strict=True), args.reference.resolve(strict=True)
    secret = secrets.token_urlsafe(24)
    env = dict(os.environ, TOKEN_MONITOR_FIXTURE_UPLOAD_SECRET=secret)
    with tempfile.TemporaryDirectory(prefix='token-monitor-subscriptions-') as directory:
        with service(exe, directory, secret) as (_, port, _, _):
            subprocess.run(['node', str(RUNNER), str(reference), f'http://{HOST}:{port}'],
                           env=env, timeout=45, check=True)
            last = request(port, '/api/subscriptions', secret)[1]
        with service(exe, directory, secret) as (_, port, _, _):
            assert request(port, '/api/subscriptions', secret)[1] == last
    print('Shared subscriptions passed.')


if __name__ == '__main__':
    main()
