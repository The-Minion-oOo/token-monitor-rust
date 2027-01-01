# Regional and workspace usage on Windows

Windows usage includes CodeBuddy, WorkBuddy, Qoder, Qoder CN, Proma, CatPaw and ZCode. CodeBuddy and WorkBuddy can show replies from their local transcripts. CodeBuddy also opens an extension request by its trace ID.

CatPaw collection is off by default. Turn on **Track** for CatPaw in the tool list under **Settings → Collection**. Turning it off stops the collection and keeps the usage of earlier days in the history. Today and All Time come from the current scan, so they leave CatPaw out until it is on again. [Coverage matrix](PROVIDER_COVERAGE.md)

## Windows replay

I used generated sessions and the same pinned Tokscale binary in Rust and Javis v0.108.0's normalizer.

| Tool | Javis normalization | Rust |
| --- | ---: | ---: |
| CodeBuddy | 174 | 174 |
| WorkBuddy | 68 | 68 |
| Qoder | 34 | 34 |
| Qoder CN | 38 | 38 |
| Proma | 33 | 33 |
| CatPaw | 47 | 47 |
| ZCode | 69 | 69 |

The replay matched four session breakdowns. It covered a CodeBuddy tool call and reply sharing a response ID, a reply with missing token data, one extension request and a WorkBuddy transcript. The WorkBuddy update moved Today from 68 to 83 tokens in 4.65 seconds in one run. CatPaw showed 27 prior-day tokens while enabled and hid them after collection was turned off and the app restarted.

One CodeBuddy record reports −1 input, 2 output and 4 cache-read tokens. Tokscale 4.27.1 counts it as 2 output and 3 cache-read tokens, because the cache can't be larger than the prompt. The total stays at five, now in model trends too, and the detail row still shows the recorded values. [Replay script](../benchmarks/windows_regional_sources.py) · [Raw results](https://github.com/The-Minion-oOo/token-monitor-rust/blob/fc0d73fbdb56ea99b1a6f850a7acfc36f89e2f22/benchmarks/windows_regional_sources_results.json)
