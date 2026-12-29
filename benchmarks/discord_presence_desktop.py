"""Verify Discord presence against an isolated local IPC receiver."""

import argparse
from contextlib import contextmanager
import json
import os
from pathlib import Path
from queue import Empty, Queue
import socket
import struct
import tempfile
from threading import Event, Thread
import time
import uuid

from headless_agent import write_codex
from native_desktop import isolated_usage_profile, running


CLIENT_ID = 1000000000000000001
PRIVATE_CANARY = 'Generated Discord account canary'


class Channel:
    def __init__(self, read, write):
        self.read = read
        self.write = write

    def read_exact(self, count):
        data = bytearray()
        while len(data) < count:
            chunk = self.read(count - len(data))
            if not chunk:
                raise EOFError('IPC stream disconnected')
            data.extend(chunk)
        return data

    def frame(self):
        opcode, count = struct.unpack('<II', self.read_exact(8))
        assert count <= 65536
        return opcode, self.read_exact(count)

    def send(self, opcode, data, *, fragmented=False):
        wire = struct.pack('<II', opcode, len(data)) + data
        if fragmented:
            self.write(wire[:3])
            time.sleep(.02)
            wire = wire[3:]
        self.write(wire)

    def packet(self):
        opcode, payload = self.frame()
        assert opcode == 1
        return json.loads(payload)

    def reply(self, value, *, fragmented=False):
        self.send(1, json.dumps(value).encode(), fragmented=fragmented)


@contextmanager
def listener(endpoint, ready):
    if os.name == 'nt':
        import _winapi as win
        name = rf'\\.\pipe\token-monitor-rust-discord-fixture-{endpoint}'

        @contextmanager
        def accept():
            # Byte-mode pipe, limited to local clients.
            handle = win.CreateNamedPipe(name, win.PIPE_ACCESS_DUPLEX | win.FILE_FLAG_FIRST_PIPE_INSTANCE,
                                        8, 1, 65536, 65536, 1000, 0)
            ready.set()
            try:
                try:
                    win.ConnectNamedPipe(handle)
                except OSError as error:
                    if error.winerror != win.ERROR_PIPE_CONNECTED:
                        raise

                def receive(size):
                    data, error = win.ReadFile(handle, size)
                    assert not error, 'Could not read fixture pipe'
                    return data

                def send(data):
                    length, error = win.WriteFile(handle, data)
                    assert not error and length == len(data), 'Could not write fixture pipe'

                yield Channel(receive, send)
            finally:
                win.CloseHandle(handle)

        yield accept
    else:
        path = Path('/tmp') / f'tm-discord-fixture-{endpoint}'
        with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as server:
            server.bind(str(path))
            try:
                path.chmod(0o600)
                server.listen(1)
                server.settimeout(54)
                ready.set()

                @contextmanager
                def accept():
                    peer, _ = server.accept()
                    with peer:
                        peer.settimeout(54)
                        yield Channel(peer.recv, peer.sendall)

                yield accept
            finally:
                path.unlink()


def accept_presence(endpoint, ready, events):
    try:
        with listener(endpoint, ready) as accept:
            for connection, message_count in enumerate((2, 1, 1)):
                with accept() as peer:
                    events.put(('connected', connection))
                    opcode, hello = peer.frame()
                    assert opcode == 0 and json.loads(hello) == {'v': 1, 'client_id': str(CLIENT_ID)}
                    peer.send(3, b'fixture ping')
                    assert peer.frame() == (4, b'fixture ping')
                    peer.reply({'cmd': 'DISPATCH', 'evt': 'READY', 'data': {
                        'user': {'username': PRIVATE_CANARY}
                    }}, fragmented=True)
                    for _ in range(message_count):
                        packet = peer.packet()
                        assert packet['cmd'] == 'SET_ACTIVITY'
                        assert type(packet['args']['pid']) is int and packet['args']['pid'] > 0
                        assert set(packet['args']) == {'pid', 'activity'}
                        activity = packet['args']['activity']
                        assert set(activity) == {'type', 'details', 'timestamps', 'buttons'}
                        assert activity['type'] == 0
                        assert set(activity['timestamps']) == {'start'}
                        start = activity['timestamps']['start']
                        assert type(start) is int and 0 <= time.time() * 1000 - start < 180_000
                        assert activity['buttons'] == [{
                            'label': 'View on GitHub',
                            'url': 'https://github.com/The-Minion-oOo/token-monitor-rust',
                        }]
                        received = time.monotonic()
                        peer.reply({'cmd': 'SET_ACTIVITY', 'nonce': packet['nonce']})
                        events.put(('published', (activity['details'], received, start)))
                    if connection == 0:
                        peer.send(2, b'{}')
                        events.put(('disconnected', time.monotonic()))
                    else:
                        clear = peer.packet()
                        assert clear['cmd'] == 'SET_ACTIVITY' and set(clear['args']) == {'pid'}
                        peer.reply({'cmd': 'SET_ACTIVITY', 'nonce': clear['nonce']})
                        events.put(('cleared', connection))
    except Exception as error:
        events.put(error)
        ready.set()


def replay(exe, scanner, root):
    directory, env, now, identity = isolated_usage_profile(root)
    endpoint = uuid.uuid4()
    env['TOKEN_MONITOR_DISCORD_FIXTURE'] = str(endpoint)
    profile = None if os.name == 'nt' else directory
    settings = directory / 'discord-presence-fixture.json'
    settings.write_text(json.dumps({'application': CLIENT_ID, 'includeTool': True, 'includeApp': True}), encoding='utf-8')
    events = Queue()
    ready = Event()
    server = Thread(target=accept_presence, args=(endpoint, ready, events), daemon=True)
    server.start()
    assert ready.wait(4), 'Fixture listener did not start'

    def receive(kind, expected=None):
        observed = events.get(timeout=54)
        if isinstance(observed, Exception):
            raise observed
        assert observed[0] == kind and (expected is None or observed[1] == expected), observed
        return observed[1]

    def expect_quiet():
        try:
            observed = events.get(timeout=.25)
        except Empty:
            return
        if isinstance(observed, Exception):
            raise observed
        raise AssertionError('Connected while sharing was off')

    def published(details):
        actual, received, started = receive('published')
        assert actual == details
        return received, started

    with running(exe, profile, env, root / 'discord.log', scanner=scanner,
                 stop_by_command=False, forbidden=(PRIVATE_CANARY,)) as (command, wait):
        def total(value):
            if os.name == 'nt':
                wait(event='render', tokens=value)
            else:
                wait(tokens=value)

        def edit(turns):
            write_codex(Path(env['HOME']), now, turns, identity)
            command('refresh')
            total(140 * turns + 210)

        total(350)
        expect_quiet()
        command('discord-on')
        receive('connected', 0)
        first, started = published('Claude · 350 tokens')
        edit(2)
        edit(3)
        second, unchanged = published('Codex · 630 tokens')
        assert second - first >= 14.9
        assert unchanged == started
        disconnected_at = receive('disconnected')
        edit(4)
        receive('connected', 1)
        _, reconnected = published('Codex · 770 tokens')
        assert time.monotonic() - disconnected_at >= 29
        assert reconnected == started
        command('discord-off')
        receive('cleared', 1)
        until = time.monotonic() + 3
        while json.loads(settings.read_text(encoding='utf-8'))['enabled'] and time.monotonic() < until:
            time.sleep(.02)
        assert not json.loads(settings.read_text(encoding='utf-8'))['enabled']
        expect_quiet()
        command('discord-on')
        receive('connected', 2)
        _, reenabled = published('Codex · 770 tokens')
        assert reenabled > started
        command('quit')
        receive('cleared', 2)

    server.join(timeout=3)
    assert not server.is_alive() and events.empty()
    return {'opt_in_verified': True, 'fields_verified': True, 'rate_limit_verified': True,
            'reconnect_verified': True, 'disable_clear_verified': True, 'exit_clear_verified': True}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--exe', required=True, type=Path)
    parser.add_argument('--scanner', type=Path)
    args = parser.parse_args()
    if not __debug__:
        parser.error('Run with Python assertions enabled')
    exe = args.exe.resolve(strict=True)
    scanner = args.scanner.resolve(strict=True) if args.scanner else None
    with tempfile.TemporaryDirectory(prefix='token-monitor-discord-') as temp:
        print(json.dumps(replay(exe, scanner, Path(temp))))


if __name__ == '__main__':
    main()
