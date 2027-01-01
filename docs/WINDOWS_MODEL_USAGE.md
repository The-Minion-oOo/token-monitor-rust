# All Time by model on Windows

This comparison uses the authenticated Hub response (`GET /api/stats`) from the packaged Javis v0.108.0 Windows app and the Rust executable. Both receive the same synthetic logs and pricing inputs. The 401-day-old Claude turn tests model attribution beyond the 400-day daily archive.

![Javis and Rust reported the same three model rows and known costs. Rust also identified 210 unpriced Claude tokens.](assets/windows-model-usage.svg)

| Client | Model ID returned by both apps | Tokens in each app | Known USD in each app |
| --- | --- | ---: | ---: |
| Codex | `gpt-5.4` | 140 | $0.00085 |
| Claude | `claude-sonnet-4-6` | 210 | $0.00135 |
| Claude | `fixture-unknown-6172` | 210 | Cost key omitted |

Both Hubs returned the same counts in `models` and `clientModels`, and the same known costs to five decimal places in `modelCosts` and `clientModelCosts`. The three rows account for all 560 tokens and $0.00220 in known cost.

Rust identified 210 tokens on `fixture-unknown-6172` in `modelUnpricedTokens` and under `claude` in `clientModelUnpricedTokens`. Javis omitted both unpriced maps. With an empty fixture, both apps emitted empty model token and cost maps, and Rust emitted empty unpriced maps. Rust publishes the model breakdown for All Time. [Recorded Hub fields and executable hashes](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/benchmarks/windows_model_usage_results.json)

## Reproduce

Follow the [Windows fixture setup](WINDOWS_ALL_TIME.md#reproduce), then run the checks with `--models`. The harness compares each model’s token count and known cost with the fixture, both across clients and within its client.

```powershell
foreach ($engine in 'electron', 'rust') {
    foreach ($scenario in 'mixed', 'empty') {
        python benchmarks/windows_all_time.py $engine --scenario $scenario --models
        if ($LASTEXITCODE -ne 0) { throw "$engine $scenario failed" }
    }
}
```
