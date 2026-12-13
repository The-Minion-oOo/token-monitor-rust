const fs = require('node:fs');
const path = require('node:path');
const assert = require('node:assert/strict');

const reference = process.argv[2];
if (!reference) throw new Error('Pass the v0.108.0 source directory.');
const directory = path.join(reference, 'src/shared/providers/cursor');
const {fetchCursorLimits} = require(path.join(directory, 'limits.js'));
const probe = require(path.join(directory, 'probe.js'));
const fixture = JSON.parse(fs.readFileSync(path.join(__dirname, 'cursor_legacy_quota_fixture.json'), 'utf8'));

async function main() {
    assert.equal(probe.PLAN_INFO_URL, 'https://cursor.com/api/dashboard/get-plan-info');
    assert.equal(probe.USAGE_SUMMARY_URL, 'https://cursor.com/api/usage-summary');
    const summary = async (usage) => {
        const report = await fetchCursorLimits({}, {
            listAccounts: () => [{id:'fixture-cursor', sessionToken:'fixture-session'}],
            probe: async (token) => {
                assert.equal(token, 'fixture-session');
                return {ok:true, usage:{...probe.parseUsageSummary(usage), planInfo:probe.parsePlanInfo(fixture.plan)}};
            },
        });
        assert.equal(report.status, 'ok');
        const {used,limit,remaining,usedPercent,resetsAt,showMeter} = report.windows.find(row => row.label === 'On-demand spend');
        return {used,limit,remaining,usedPercent,resetsAt,showMeter};
    };
    const withoutSummaryReset = {...fixture.usage};
    delete withoutSummaryReset.billingCycleEnd;
    const fromSummary = await summary(fixture.usage);
    const fromPlan = await summary(withoutSummaryReset);
    assert.deepEqual(fromSummary, {used:12.5,limit:50,remaining:37.5,usedPercent:25,resetsAt:'2027-01-01T00:00:00.000Z',showMeter:false});
    assert.deepEqual(fromPlan, fromSummary);
    console.log(JSON.stringify({fromSummary, fromPlan}, null, 2));
}

main().catch((error) => {
    console.error(error);
    process.exitCode = 1;
});
