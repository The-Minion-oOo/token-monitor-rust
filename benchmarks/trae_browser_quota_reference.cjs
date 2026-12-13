const assert = require('node:assert/strict');
const path = require('node:path');
const fs = require('node:fs');
const reference = process.argv[2];
if (!reference) throw new Error('Pass the v0.108.0 source directory.');
const {fetchTraeLimits} = require(path.join(reference, 'src/shared/providers/trae/limits.js'));
const fixture = JSON.parse(fs.readFileSync(path.join(__dirname, 'trae_browser_quota_fixtures.json'), 'utf8'));
async function main() {
    const result = {};
    for (const name of ['current','overage','zero']) {
        let requests = 0;
        const report = await fetchTraeLimits({traeCookie:'sessionid=fixture-session'}, {
            env: {},
            fetch: async (url, options) => {
                requests++;
                assert.equal(options.method,'POST');
                assert.equal(options.redirect,'error');
                assert.equal(options.credentials,'omit');
                assert.equal(options.headers.Cookie,'sessionid=fixture-session');
                assert.equal(options.headers.Origin,'https://www.trae.cn');
                if (requests === 1) {
                    assert.equal(url,'https://api.trae.cn/cloudide/api/v3/common/GetUserToken');
                    assert.equal(options.headers.Authorization,undefined);
                    assert.deepEqual(JSON.parse(options.body),{});
                    return Response.json(fixture.exchange);
                }
                assert.equal(requests,2);
                assert.equal(url,'https://api.trae.cn/trae/api/v2/pay/user_current_entitlement_list');
                assert.equal(options.headers.Authorization,'Cloud-IDE-JWT fixture-trae-token');
                assert.deepEqual(JSON.parse(options.body),{require_usage:true,full_data:true});
                return Response.json(fixture[name]);
            },
        });
        assert.equal(report.status,'ok');
        assert.equal(requests,2);
        const [{used,limit,remaining,usedPercent,showMeter,resetsAt}] = report.windows;
        assert.equal(resetsAt,null);
        result[name] = {used,limit,remaining,usedPercent,showMeter,resetsAt};
    }
    assert.equal(result.current.used,2455.51);
    assert.equal(result.current.limit,15800);
    assert.equal(result.current.remaining,13344.49);
    assert.equal(result.overage.usedPercent,100);
    assert.equal(result.overage.remaining,0);
    assert.equal(result.zero.showMeter,false);
    assert.equal(result.zero.used,7.5);
    console.log(JSON.stringify(result,null,2));
}
main().catch(error => { console.error(error);process.exitCode=1; });
