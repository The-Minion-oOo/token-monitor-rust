# Today and This Month by model on Windows

The packaged Javis v0.108.0 Windows app and the Rust desktop Hub read identical generated logs in separate temporary profiles. The local date was December 11, 2026 (America/Chicago). Both clients used the same pinned Tokscale scanner and offline prices.

![Windows model and cost comparison. Both Hubs returned 430 tokens and $0.00220 for Today, and 640 tokens and $0.00355 for This Month. The November 30 model appears only in All Time.](assets/windows-period-models.svg)

| Period | Tokens in each Hub | Known USD in each Hub | Rust unpriced tokens |
| --- | ---: | ---: | ---: |
| Today | 430 | $0.00220 | 30 |
| This Month | 640 | $0.00355 | 30 |
| All Time | 950 | $0.00420 | 240 |

The December 1 Sonnet turn adds 210 tokens and $0.00135 to This Month. The November 30 turn appears only in All Time. For both Today and This Month, Rust explicitly prices 50 free tokens at $0 and attributes 30 unpriced tokens to the unknown Claude model. Javis omits cost entries for both models and omits the unpriced counts. The same distinctions appear in the per-client model rows. [Recorded period, client and model fields](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/benchmarks/windows_period_models_results.json)

## Fixture

| Local date | Client and model | Input | Output | Known USD |
| --- | --- | ---: | ---: | ---: |
| Dec 11 | Codex · `gpt-5.4` | 100 | 40 | $0.00085 |
| Dec 11 | Claude · `claude-sonnet-4-6` | 150 | 60 | $0.00135 |
| Dec 11 | Claude · `fixture-free-6172` | 42 | 8 | $0.00000 |
| Dec 11 | Claude · `fixture-unknown-6172` | 21 | 9 | No price |
| Dec 1 | Claude · `claude-sonnet-4-6` | 150 | 60 | $0.00135 |
| Nov 30 | Claude · `fixture-prev-6172` | 70 | 30 | $0.00065 |
| 401 days before Dec 11 | Claude · `fixture-unknown-6172` | 150 | 60 | No price |

The fixture gives the free model explicit zero input and output rates and leaves the unknown model out of the price catalog. Tokscale marked the free row as a catalog estimate and the unknown row as unknown. The November 30 turn and the 401-day-old turn count toward All Time.

## Calendar boundary checks

The Rust collector test `recent_model_windows_use_local_calendar_dates_and_distinct_coverage` covers leap day, March 1, and January dates. It includes records from the previous month, the first of the current month, the selected day and the following day. The Hub test `month_rollover_keeps_daily_history_and_excludes_old_pricing` checks that December 31 remains in daily history after January 1, that January uses its own model rows and cost, and that a same-total input-to-output correction withholds stale prices. These checks run without changing the Windows clock.

## Android companion

Android v0.108.0 r1 used a separate test pairing with the Hub from the portable ZIP. I scaled the same fixture by 1,000 for the phone display. **DAY → Models** showed 430,000 tokens and $2.20 in known cost. **MONTH → This month → Models** showed 640,000 tokens and $3.55. Both showed 30,000 unpriced tokens and an explicit $0.00 for 50,000 free tokens. The November model was absent in both views. With the month view open, a new 210,000-token Sonnet turn moved it to 850,000 tokens and $4.90 without reconnecting.

## Reproduce

Follow the [Windows fixture setup](WINDOWS_ALL_TIME.md#reproduce). From the repository root run the following on Windows.

```powershell
foreach ($engine in 'electron', 'rust') {
    python benchmarks/windows_all_time.py $engine --scenario calendar
    if ($LASTEXITCODE -ne 0) { throw "$engine calendar check failed" }
}
```

The harness uses the machine’s current local calendar. On the first day of a month, it skips the earlier same-month turn and checks that Today and This Month have the same totals. It reads all three periods through authenticated `GET /api/stats` and checks global, per-client and per-model results against the fixture.
