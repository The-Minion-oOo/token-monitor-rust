const fs = require('node:fs');
const path = require('node:path');
const assert = require('node:assert/strict');

const reference = process.argv[2];
if (!reference) throw new Error('Pass the v0.108.0 source directory.');
const provider = (name) => require(path.join(reference, 'src/shared/providers', name, 'limits.js'));
const fixtures = JSON.parse(fs.readFileSync(path.join(__dirname, 'dashboard_quota_fixtures.json'), 'utf8'));

function summary(window) {
    return {
        used: window.usedPercent,
        total: window.limit,
        reset: window.resetsAt ?? null,
    };
}

async function main() {
    const zed = provider('zed');
    const command = provider('commandcode');
    const mistral = provider('mistral');
    assert.equal(zed.ZED_BILLING_USAGE_URL, 'https://cloud.zed.dev/frontend/billing/usage');
    assert.equal(command.COMMANDCODE_CREDITS_URL, 'https://api.commandcode.ai/internal/billing/credits');
    assert.equal(zed.normalizeZedCookieHeader('other=discard; zed.session=fixture'), 'zed.session=fixture');
    assert.equal(command.normalizeCommandcodeCookieHeader('better-auth.session_token=discard'), '');

    const zedWindows = zed.parseZedBillingUsage(fixtures.zed).windows;
    const unlimited = zed.parseZedBillingUsage(fixtures.zed_unlimited).windows[0];
    assert.equal(unlimited.showMeter, false);
    assert.equal(unlimited.detail, 'Unlimited');
    const balances = command.parseCommandcodeCredits(fixtures.commandcode);

    let consultedConsole = false;
    const response = await mistral.fetchMistralLimits({mistralCookie:'ory_session_fixture=fixture-session; csrftoken=fixture-csrf; noise=discard'}, {
        env: {},
        async fetch(raw, options) {
            const url = new URL(raw);
            if (url.hostname === 'admin.mistral.ai') return {ok:false, status:404};
            assert.equal(url.hostname, 'console.mistral.ai');
            assert.equal(url.pathname, '/api-ui/trpc/billing.vibeUsage');
            assert.equal(url.searchParams.get('batch'), '1');
            assert.deepEqual(JSON.parse(url.searchParams.get('input')), {'0':{json:null,meta:{values:['undefined'],v:1}}});
            assert.equal(options.headers.Cookie, 'ory_session_fixture=fixture-session; csrftoken=fixture-csrf');
            assert.equal(options.headers['X-CSRFTOKEN'], 'fixture-csrf');
            consultedConsole = true;
            return {ok:true, async json() {return fixtures.mistral;}};
        },
    });
    assert.equal(consultedConsole, true);
    assert.equal(response.status, 'ok');

    const report = {
        zed: zedWindows.map(summary),
        zed_unlimited: unlimited.detail,
        commandcode: {
            monthlyRemaining: balances.monthlyRemaining,
            purchasedCredits: balances.purchasedCredits,
            windows: [summary(balances.fiveHour), summary(balances.weekly)],
        },
        mistral: summary(response.windows[0]),
    };
    assert.deepEqual(report, {
        zed:[{used:25,total:15,reset:null},{used:12,total:100,reset:null}],
        zed_unlimited:'Unlimited',
        commandcode:{monthlyRemaining:4.125,purchasedCredits:12.34,windows:[
            {used:25,total:40,reset:'2027-01-01T04:00:00.000Z'},
            {used:35,total:100,reset:'2027-01-04T00:00:00.000Z'},
        ]},
        mistral:{used:42.5,total:null,reset:'2027-01-01T04:00:00.000Z'},
    });
    console.log(JSON.stringify(report, null, 2));
}

main().catch((error) => {
    console.error(error);
    process.exitCode = 1;
});
