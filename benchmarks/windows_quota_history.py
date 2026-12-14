"""Verify Windows quota-history isolation with generated Codex and Claude readings."""

import argparse
import hashlib
import json
import os
from pathlib import Path
from queue import Empty
import subprocess
import tempfile
import time

def mock_codex(root):
    code = root / 'mock-codex.cs'
    code.write_text(r"""
using System;
using System.IO;
using System.Net;
using System.Net.Sockets;
using System.Text;
using System.Text.RegularExpressions;
static class MockCodex {
    static bool CheckProxy(string expected) {
        if (!File.Exists(expected)) return true;
        string[] fields = File.ReadAllLines(expected);
        string http = Environment.GetEnvironmentVariable("HTTP_PROXY") ?? "";
        string https = Environment.GetEnvironmentVariable("HTTPS_PROXY") ?? "";
        string all = Environment.GetEnvironmentVariable("ALL_PROXY") ?? "";
        string bypass = Environment.GetEnvironmentVariable("NO_PROXY") ?? "";
        if (http != fields[0] || https != fields[1] || all != fields[2] || bypass != fields[3]) return false;
        Uri address;
        if (!Uri.TryCreate(https, UriKind.Absolute, out address) || address.Host != "127.0.0.1") return false;
        try {
            using (TcpClient connection = new TcpClient()) {
                connection.ReceiveTimeout = 2500;
                connection.SendTimeout = 2500;
                connection.Connect(IPAddress.Loopback, address.Port);
                using (NetworkStream stream = connection.GetStream()) {
                    byte[] data = Encoding.ASCII.GetBytes("CONNECT quota.fixture.invalid:443 HTTP/1.1\r\nHost: quota.fixture.invalid:443\r\n\r\n");
                    stream.Write(data, 0, data.Length);
                    using (StreamReader response = new StreamReader(stream)) {
                        return (response.ReadLine() ?? "").StartsWith("HTTP/1.1 200 ");
                    }
                }
            }
        } catch (Exception) { return false; }
    }

    static void Main() {
        foreach (string name in new[] {"OPENAI_API_KEY", "CODEX_API_KEY", "CODEX_ACCESS_TOKEN"}) {
            if (Environment.GetEnvironmentVariable(name) != null) Environment.Exit(3);
        }
        string home = Environment.GetEnvironmentVariable("CODEX_HOME");
        string[] replies = File.ReadAllLines(Path.Combine(home, "mock-quota-replies.txt"));
        for (string line = Console.ReadLine(); line != null; line = Console.ReadLine()) {
            Match id = Regex.Match(line, "\"id\"\\s*:\\s*([1-4])");
            if (id.Success) {
                int number = int.Parse(id.Groups[1].Value);
                if (number == 2 && !CheckProxy(Path.Combine(home, "mock-proxy-expected.txt"))) {
                    Console.WriteLine("{\"id\":2,\"error\":{}}");
                } else {
                    Console.WriteLine(replies[number - 1]);
                }
            }
        }
    }
}
""", encoding='utf-8')
    compiler = Path(os.environ['WINDIR']) / 'Microsoft.NET/Framework64/v4.0.30319/csc.exe'
    output = root / 'codex.exe'
    subprocess.run([compiler, '/nologo', f'/out:{output}', code], check=True, timeout=20)
    return output


def check(exe, scanner, root):
    from windows_activity import run_app
    from windows_baseline import RenderEvents, roots_and_settings, send_command

    _, env = roots_and_settings(root)
    mock_codex(root)
    env['PATH'] = str(root) + os.pathsep + env['PATH']
    codex_home = Path(env['CODEX_HOME'])
    codex_home.mkdir()
    history_dir = Path(env['TOKSCALE_CONFIG_DIR']).with_name('usage')
    state = codex_home / 'mock-quota-replies.txt'
    observations = []
    reset = int(time.time()) + 3600

    def tell_codex(used, user, workspace, after_workspace=None):
        def identity(host):
            if host is None:
                return {'account': None}
            return {'account': {'type': 'chatgpt', 'email': 'fixture@example.invalid'},
                    'userId': user, 'workspaceRouting': {'chatgptAccountId': host}}
        payload = {'rateLimits': {'primary': {
            'usedPercent': used, 'windowDurationMins': 300, 'resetsAt': reset}}}
        data = [{}, payload, identity(workspace), identity(after_workspace or workspace)]
        state.write_text(''.join(json.dumps({'id': i, 'result': result}) + '\n'
                                 for i, result in enumerate(data, 1)), encoding='utf-8')

    def tell_claude(used, profile=None):
        args = [exe, '--claude-statusline']
        if profile is not None:
            args += ['--claude-history-profile', profile]
        payload = {'rate_limits': {'five_hour': {'used_percentage': used, 'resets_at': reset}}}
        subprocess.run(args, env=env, input=json.dumps(payload).encode(), capture_output=True,
                       check=True, timeout=10)

    def view(process, after_restart):
        events = RenderEvents(process)

        def expect(label, mode, remaining, samples):
            started = time.perf_counter()
            send_command(process, mode + '-limits')
            stop = started + 15
            while time.perf_counter() < stop:
                try:
                    item = events.events.get(timeout=max(0.01, stop-time.perf_counter()))
                except Empty:
                    break
                if isinstance(item, Exception):
                    raise item
                at, event = item
                if (at >= started and event.get('event') == mode + 'limits'
                        and event.get('status') == 'current'
                        and remaining in event.get('rows', [])
                        and event.get('history_samples') == samples):
                    observations.append({'scenario': label, 'history_samples': samples,
                                         'remaining': remaining,
                                         'refresh_ms': round((at-started)*1000, 1)})
                    return
            raise AssertionError((label, remaining, samples))

        if not after_restart:
            tell_codex(12, 'fixture-user-one', 'fixture-workspace-one')
            expect('Codex first workspace', 'codex', '88% left', 1)
            tell_codex(34, 'fixture-user-one', 'fixture-workspace-two')
            expect('Codex same user in another workspace', 'codex', '66% left', 1)
            tell_codex(40, 'fixture-user-two', 'fixture-workspace-one')
            expect('Codex other user in first workspace', 'codex', '60% left', 1)
            tell_codex(18, 'fixture-user-one', 'fixture-workspace-one')
            expect('Codex back in first workspace', 'codex', '82% left', 2)
            tell_codex(24, 'fixture-user-one', 'fixture-workspace-one', 'fixture-workspace-two')
            expect('Codex workspace changes during refresh', 'codex', '76% left', None)
            tell_codex(92, None, None)
            expect('Codex reading without identity', 'codex', '8% left', None)
            tell_claude(20)
            expect('Claude Code without history profile', 'claude', '80% left', None)
            tell_claude(20, 'personal')
            expect('Claude Code personal profile', 'claude', '80% left', 1)
            tell_claude(42, 'work')
            expect('Claude Code work profile', 'claude', '58% left', 1)
            tell_claude(24, 'personal')
            expect('Claude Code back to personal profile', 'claude', '76% left', 2)
        else:
            tell_codex(18, 'fixture-user-one', 'fixture-workspace-one')
            expect('Codex reopens the same history without a duplicate', 'codex', '82% left', 2)
            tell_claude(24, 'personal')
            expect('Claude Code reopens the same history without a duplicate', 'claude', '76% left', 2)
        send_command(process, 'quit')
        assert process.wait(timeout=10) == 0

    command = [exe, '--benchmark', '--scanner', scanner]
    run_app(root, env, command, lambda process: view(process, False), rust=True)
    run_app(root, env, command, lambda process: view(process, True), rust=True)
    for tool, counts in [('codex', [1, 1, 2]), ('claude', [1, 2])]:
        content = (history_dir / f'{tool}-quota-history.json').read_text(encoding='utf-8')
        assert all(private not in content for private in (
            'fixture-user', 'fixture-workspace', 'fixture@example.invalid', 'personal', 'work'))
        assert sorted(len(samples) for samples in json.loads(content).values()) == counts
    return observations


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--exe', type=Path, required=True)
    parser.add_argument('--scanner', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    exe = args.exe.resolve(strict=True)
    scanner = args.scanner.resolve(strict=True)
    with tempfile.TemporaryDirectory(prefix='token-monitor-quota-history-') as temp:
        observations = check(exe, scanner, Path(temp))
    with exe.open('rb') as artifact:
        result = {'exe_sha256': hashlib.file_digest(artifact, 'sha256').hexdigest(),
                  'observations': observations}
    args.output.write_text(json.dumps(result, indent=2) + '\n', encoding='utf-8')
    print(f'Verified {len(observations)} Windows quota-history transitions.')


if __name__ == '__main__':
    main()
