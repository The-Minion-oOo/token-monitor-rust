const fs = require('node:fs');
const path = require('node:path');
const assert = require('node:assert/strict');

const reference = process.argv[2];
if (!reference) throw new Error('Pass the v0.108.0 source directory.');
const provider = (id) => require(path.join(reference, 'src/shared/providers', id, 'limits.js'));
const fixture = JSON.parse(fs.readFileSync(path.join(__dirname, 'web_quota_fixtures.json'), 'utf8'));

function percentages(windows) {
    return windows.filter((row) => row.showMeter !== false)
        .map((row) => row.usedPercent ?? (row.used / row.limit) * 100)
        .filter(Number.isFinite)
        .map((used) => Math.round(used * 1e8) / 1e8);
}

async function main() {
    const notion = provider('notion');
    const verified = notion.parseNotionSpaces(fixture.notion_spaces, fixture.notion_workspace);
    assert.ok(verified.accountKey);
    const openDesign = await provider('opendesign').fetchOpendesignLimits({ opendesignCookie: 'fixture=yes' }, {
        env: {},
        fetch: async (url, request) => {
            assert.equal(new URL(url).origin, 'https://amr-api.open-design.ai');
            assert.equal(request.method, 'GET');
            assert.equal(request.headers.Cookie, 'fixture=yes');
            assert.equal(request.redirect, 'error');
            if (url.endsWith('/workspaces/current')) {
                return { status: 200, json: async () => fixture.opendesign_current };
            }
            assert.equal(url, 'https://amr-api.open-design.ai/api/v1/workspaces/workspace-fixture/billing/coding-plan-usage');
            assert.equal(request.headers['X-Vela-Workspace-Id'], 'workspace-fixture');
            return { status: 200, json: async () => fixture.opendesign };
        },
    });
    assert.equal(openDesign.status, 'ok');
    const hark = provider('hark').windowsFromSummary(fixture.hark).windows;
    const manus = provider('manus').parseManusCredits(fixture.manus);
    const stepfun = provider('stepfun');
    const ollama = provider('ollama');
    const webWallet = ollama.parseOllamaUsageHtml(fixture.ollama_monthly).windows;
    const alibaba = provider('alibaba').parsePersonalUsage(fixture.alibaba_token, {}, {});
    const actual = {
        hark: { windows: percentages(hark), topUp: hark.at(-1).used },
        manus: { windows: percentages(manus.windows), credits: manus.total },
        trae: percentages([provider('trae').parseTraeEntUsage(fixture.trae).window]),
        stepFun: percentages(stepfun.parseStepfunUsage(fixture.stepfun)),
        stepFunCredits: percentages(stepfun.parseStepfunUsage(fixture.stepfun_credits)),
        notion: percentages(notion.parseNotionAllowance(fixture.notion).windows),
        openDesign: percentages(openDesign.windows),
        ollamaLegacy: percentages(ollama.parseOllamaUsageHtml(fixture.ollama_legacy).windows),
        ollamaWallet: { windows: percentages(webWallet), balance: webWallet[1].remaining, spent: webWallet[2].used },
        alibabaToken: [alibaba.fiveHourPercent, alibaba.weeklyPercent],
    };
    assert.deepEqual(actual, {
        hark: { windows: [25, 20, 20], topUp: 1.75 },
        manus: { windows: [70, 40], credits: 800 },
        trae: [15],
        stepFun: [25, 50],
        stepFunCredits: [25],
        notion: [25, 50],
        openDesign: [30, 60],
        ollamaLegacy: [25, 60],
        ollamaWallet: { windows: [12.5], balance: 12.34, spent: 2.5 },
        alibabaToken: [25, 50],
    });
    console.log(JSON.stringify(actual, null, 2));
}

main().catch((error) => {
    console.error(error);
    process.exitCode = 1;
});
