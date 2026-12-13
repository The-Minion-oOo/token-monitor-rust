const fs = require('node:fs');
const path = require('node:path');
const assert = require('node:assert/strict');

const reference = process.argv[2];
if (!reference) throw new Error('Pass the v0.108.0 source directory.');
const provider = (file) => require(path.join(reference, 'src/shared/providers', file));
const fixtures = JSON.parse(fs.readFileSync(path.join(__dirname, 'cloud_quota_fixtures.json'), 'utf8'));
const at = '2027-01-01T00:02:00.000Z';
const percent = (window) => window.usedPercent ?? (window.used / window.limit) * 100;
const percentages = (windows) => windows.map((row) => Math.round(percent(row) * 1e8) / 1e8);

async function main() {
    const { fetchOpenRouterAccount } = provider('openrouter/limits');
    const key = await fetchOpenRouterAccount('Fixture', 'synthetic-key', {
        now: () => Date.parse(at),
        fetch: async (url, { headers }) => {
            assert.equal(headers.Authorization, 'Bearer synthetic-key');
            if (url.endsWith('/key')) return { ok: true, json: async () => fixtures.openrouter_key };
            assert.ok(url.endsWith('/credits'));
            return { ok: false, status: 403 };
        },
    });
    const credits = await fetchOpenRouterAccount('Fixture', 'synthetic-admin', {
        now: () => Date.parse(at),
        fetch: async (url, { headers }) => {
            assert.equal(headers.Authorization, 'Bearer synthetic-admin');
            if (url.endsWith('/credits')) return { ok: true, json: async () => fixtures.openrouter_credits };
            assert.ok(url.endsWith('/key'));
            return { ok: false, status: 403 };
        },
    });
    const { parseOllamaBalance } = provider('ollama/limits');
    const monthly = parseOllamaBalance(fixtures.ollama_monthly).windows;
    const legacy = parseOllamaBalance(fixtures.ollama_legacy).windows;
    const { fetchArkcliLimits } = provider('volcengine/arkcli');
    const run = (fixture) => fetchArkcliLimits({
        runArkcli: async (args) => {
            assert.deepEqual(args, ['usage', 'plan', '--format', 'json']);
            return fixture;
        },
    }, at);
    const ark = await run(fixtures.volcengine);
    const failed = structuredClone(fixtures.volcengine);
    failed.items[1].error = 'synthetic unavailable';
    const partial = await run(failed);
    const actual = {
        openRouterKey: { used: percentages(key.windows), weekSpend: key.balance.weekSpend },
        openRouterCredits: credits.balance.amount,
        ollamaMonthly: {
            used: percentages(monthly.filter((row) => row.showMeter)),
            included: monthly[0].remaining,
            purchased: monthly[1].remaining,
            reset: monthly[0].resetsAt,
        },
        ollamaLegacy: {
            used: percentages(legacy.filter((row) => row.showMeter)),
            purchased: legacy[2].remaining,
        },
        ark: Object.fromEntries(ark.map((row) => [row.accountLabel, percentages(row.windows)])),
        partial: Object.fromEntries(partial.map((row) => [row.accountLabel, row.status])),
    };
    assert.deepEqual(actual, {
        openRouterKey: { used: [32.5], weekSpend: 13.1 },
        openRouterCredits: 74.75,
        ollamaMonthly: { used: [27.5], included: 72.5, purchased: 25, reset: '2027-02-01T00:00:00.000Z' },
        ollamaLegacy: { used: [25, 60], purchased: 0 },
        ark: { 'Coding Plan': [15, 25], 'Agent Plan': [25, 0] },
        partial: { 'Coding Plan': 'ok', 'Agent Plan': 'unavailable' },
    });
    console.log(JSON.stringify(actual, null, 2));
}

main().catch((error) => {
    console.error(error);
    process.exitCode = 1;
});
