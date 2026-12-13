const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const assert = require('node:assert/strict');
const reference = process.argv[2];
if (!reference) throw new Error('Pass the v0.108.0 source directory.');
const provider = (file) => require(path.join(reference, 'src/shared/providers', file));
const fixtures = JSON.parse(fs.readFileSync(path.join(__dirname, 'tool_quota_fixtures.json'), 'utf8'));
const at = Date.parse('2027-01-01T00:02:00Z');

async function main() {
    const bits = (windows) => windows.map(({ usedPercent }) => usedPercent);
    const iso = (windows) => windows.map(({ resetsAt }) => resetsAt || null);
    const open = provider('opencode/goApi').parseGoUsage(fixtures.opencode);
    const factory = provider('factory/limits').parseFactoryTokenRateLimits(fixtures.factory, at);
    const deep = provider('deepseek/limits').selectFundedRow(fixtures.deepseek.balance_infos);
    const minimax = provider('minimax/limits').parseMinimaxTiers(fixtures.minimax);
    const muse = provider('muse/limits').parseMuseUsage(JSON.stringify(fixtures.muse));
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'agy-quota-fixture-'));
    let agy;
    try {
        const command = path.join(dir, process.platform === 'win32' ? 'agy.exe' : 'agy');
        fs.writeFileSync(command, '');
        agy = await provider('antigravity/cliQuota').readAntigravityCliQuota({
            env: { PATH: dir },
            execFile(file, args, _options, callback) {
                assert.equal(file, command);
                if (args[0] !== '--version') assert.deepEqual(args, ['usage', '--json']);
                const output = args[0] === '--version' ? '1.5.22' : JSON.stringify(fixtures.antigravity);
                setImmediate(() => callback(null, output));
                return { stdin: { end() {} } };
            },
        });
    } finally {
        fs.unlinkSync(path.join(dir, process.platform === 'win32' ? 'agy.exe' : 'agy'));
        fs.rmdirSync(dir);
    }
    const actual = {
        opencode: { used: bits(open), resets: iso(open) },
        factory: {
            used: bits(factory.windows),
            resets: iso(factory.windows),
            usdBalance: factory.balance.amount,
        },
        deepseek: { currency: deep.currency, balance: deep.amount },
        minimax: { used: bits(minimax), resets: iso(minimax) },
        antigravity: agy.windows.filter(({ showMeter }) => showMeter).map(({ remainingFraction, resetTime }) => ({
            used: (1 - remainingFraction) * 100,
            reset: new Date(resetTime).toISOString(),
        })),
        muse: { used: bits(muse.windows), resets: iso(muse.windows), observed: new Date(muse.asOfMs).toISOString() },
    };
    const first = '2027-01-01T04:00:00.000Z';
    const week = '2027-01-04T00:00:00.000Z';
    const month = '2027-02-01T00:00:00.000Z';
    assert.deepEqual(actual, {
        opencode: { used: [30, 100, 50], resets: [first, week, month] },
        factory: { used: [20, 40, 0, 10, 15, 25], resets: [first, week, null, first, week, month], usdBalance: 12.34 },
        deepseek: { currency: 'CNY', balance: 12.34 },
        minimax: { used: [25, 40], resets: [first, week] },
        antigravity: [{ used: 75, reset: first }, { used: 50, reset: week }],
        muse: { used: [35, 55], resets: [first, week], observed: '2027-01-01T00:00:00.000Z' },
    });
    console.log(JSON.stringify(actual, null, 2));
}

main().catch((error) => {
    console.error(error);
    process.exitCode = 1;
});
