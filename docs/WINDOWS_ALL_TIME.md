# All Time on Windows

The comparison reads the authenticated `/api/stats` endpoint used by Hub clients. It uses the packaged Javis Windows app (v0.108.0), the Rust desktop app, and the same bundled Tokscale executable.

![All Time on the mixed fixture. Both apps returned 560 tokens and $0.00220 in known cost. Rust reported 210 unpriced tokens. Javis omitted the count.](assets/windows-all-time.svg)

Both apps reported 140 Codex tokens at $0.00085 and 420 Claude tokens at $0.00135. The Rust Hub attributed all 210 unpriced tokens to Claude. Javis omitted the aggregate and per-client unpriced fields. On the empty fixture, both apps returned an explicit All Time period with zero tokens and $0. Rust also returned zero unpriced tokens.

These cost comparisons cover All Time. Today and Month use a separate aggregation path in Rust. The [recorded Hub fields and executable hashes](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/benchmarks/windows_all_time_results.json) include each app’s responses for all three periods.

## Fixture

Each app starts in a fresh temporary profile. Both receive the same generated Codex and Claude JSONL, with matching offline pricing inputs. One Claude turn falls 401 days before the run date, beyond the Rust archive’s 400-day window. A second run starts with empty log directories.

| Turn | Input tokens | Output tokens | Input / output USD per million | Expected known USD |
| --- | ---: | ---: | --- | ---: |
| Codex today, GPT-5.4 | 100 | 40 | $2.50 / $15 | $0.00085 |
| Claude today, Sonnet 4.6 | 150 | 60 | $3 / $15 | $0.00135 |
| Claude 401 days ago, synthetic model | 150 | 60 | No fixture price | — |

The mixed fixture contains 560 tokens. The 350 priced tokens contribute $0.00220. The remaining 210 tokens belong to the synthetic model.

## Reproduce

Install Javis v0.108.0 and build Rust with `cargo build --release --locked`. In a Python environment with `psutil` and `websocket-client` installed, run the four checks from the repository root.

```powershell
foreach ($engine in 'electron', 'rust') {
    foreach ($scenario in 'mixed', 'empty') {
        python benchmarks/windows_all_time.py $engine --scenario $scenario
        if ($LASTEXITCODE -ne 0) { throw "$engine $scenario failed" }
    }
}
```

The harness launches each app on a random port with a generated bearer secret. It sends requests over loopback. Javis’s packaged Hub listens on all interfaces. The harness verifies the installed scanner hash before starting and checks each app’s lifetime token and cost totals against the fixture. Rust also checks the unpriced token count for each client.
