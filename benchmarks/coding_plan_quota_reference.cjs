const fs = require('node:fs');
const path = require('node:path');
const assert = require('node:assert/strict');
const reference = process.argv[2];
if (!reference) throw new Error('Pass the v0.108.0 source directory.');
const provider = (file) => require(path.join(reference, 'src/shared/providers', file));
const fixtures = JSON.parse(fs.readFileSync(path.join(__dirname, 'coding_plan_quota_fixtures.json'), 'utf8'));

const order = ['5-hour', 'Weekly', 'Monthly', 'MCP'];
function rows(windows) {
    return [...windows].sort((a, b) => order.indexOf(a.label) - order.indexOf(b.label)).map((row) => ({
        label: row.label,
        used: row.usedPercent,
        reset: row.resetsAt || null,
        minutes: row.windowMinutes ?? null,
        ...(row.detail ? { detail: row.detail } : {})
    }));
}

async function main() {
    const kimi = provider('kimi/limits');
    const zai = provider('zai/limits');
    const team = provider('zaiteam/limits');
    assert.equal(kimi.KIMI_CODE_USAGES_URL, 'https://api.kimi.com/coding/v1/usages');
    assert.equal(zai.zaiQuotaUrl('global'), 'https://api.z.ai/api/monitor/usage/quota/limit');
    assert.equal(zai.zaiQuotaUrl('bigmodel-cn'), 'https://open.bigmodel.cn/api/monitor/usage/quota/limit');
    await assert.rejects(zai.readZaiBody({ json: async () => fixtures.glm_denied }, 'fixture'),
                         { status: 'unauthorized' });
    const teamReport = await team.fetchZaiTeamLimits({
        zaiTeamApiKey: 'fixture-team', zaiTeamOrganizationId: 'fixture-org', zaiTeamProjectId: 'fixture-project'
    }, { env: {}, async fetch(url, options) {
        assert.equal(url, 'https://open.bigmodel.cn/api/monitor/usage/quota/limit?type=2');
        assert.deepEqual(options.headers, { Authorization:'Bearer fixture-team',
            'bigmodel-organization':'fixture-org', 'bigmodel-project':'fixture-project', Accept:'application/json' });
        return { ok:true, async json() { return fixtures.glm_team; } };
    }});
    assert.equal(teamReport.status, 'ok');

    const report = {
        kimi_legacy: rows(kimi.parseKimiUsage(fixtures.kimi_legacy).windows),
        kimi_current: rows(kimi.parseKimiUsage(fixtures.kimi_current).windows),
        glm_global: rows(zai.parseZaiUsage(fixtures.glm_global).windows),
        glm_china: rows(zai.parseZaiUsage(fixtures.glm_china).windows),
        glm_team: rows(teamReport.windows)
    };
    const hour = '2027-01-01T04:00:00.000Z';
    const week = '2027-01-04T00:00:00.000Z';
    const month = '2027-02-01T00:00:00.000Z';
    assert.deepEqual(report, {
        kimi_legacy: [
            { label:'5-hour', used:25, reset:hour, minutes:300 },
            { label:'Weekly', used:37.5, reset:week, minutes:10080 }
        ],
        kimi_current: [
            { label:'5-hour', used:62.5, reset:hour, minutes:300 },
            { label:'Monthly', used:100, reset:month, minutes:null, detail:'Kimi 87.5% · Code 37.5%' }
        ],
        glm_global: [
            { label:'5-hour', used:37.5, reset:hour, minutes:300 },
            { label:'Weekly', used:60, reset:week, minutes:10080 },
            { label:'MCP', used:20, reset:month, minutes:null }
        ],
        glm_china: [{ label:'5-hour', used:25, reset:hour, minutes:300 }],
        glm_team: [{ label:'5-hour', used:20, reset:hour, minutes:300 }]
    });
    console.log(JSON.stringify(report, null, 2));
}
main().catch((error) => {
    console.error(error);
    process.exitCode = 1;
});
