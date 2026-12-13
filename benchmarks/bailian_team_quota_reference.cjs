const assert = require('node:assert/strict');
const {EventEmitter} = require('node:events');
const path = require('node:path');
const fs = require('node:fs');
const reference = process.argv[2];
if (!reference) throw new Error('Pass the v0.108.0 source directory.');
const {fetchAlibabaLimits} = require(path.join(reference, 'src/shared/providers/alibaba/limits.js'));
const fixture = JSON.parse(fs.readFileSync(path.join(__dirname, 'bailian_team_quota_fixtures.json'), 'utf8'));

async function read(pages) {
    let calls = 0;
    const [result] = await fetchAlibabaLimits({ alibabaVariant:'cn' }, {
        env: { PATH:'/fixture/bin', HOME:'/fixture/home' },
        now: () => Date.parse(fixture.observed),
        platform: 'linux',
        existsSync: file => file === '/fixture/bin/bl',
        fetch: () => { throw new Error('Unexpected provider request'); },
        execFile(executable,args,_options,callback) {
            assert.equal(executable,'/fixture/bin/bl');
            assert.deepEqual(args,['token-plan','list-seats','--page-no',String(calls+1),'--page-size','10','--output','json']);
            const data = pages[calls++];
            assert.ok(data);
            const child = new EventEmitter();
            child.stdin = {end(){}};
            child.kill = () => {};
            queueMicrotask(() => callback(null,JSON.stringify(data)));
            return child;
        },
    });
    assert.equal(result.status,'ok');
    assert.equal(result.source,'cli');
    assert.equal(calls,pages.length);
    return result.windows.map(({used,limit,remaining,resetsAt}) => ({used,limit,remaining,resetsAt}));
}

async function main() {
    const multiPage = await read(fixture.multi_page);
    const mixedCycles = await read(fixture.mixed_cycles);
    const expired = await read(fixture.expired);
    assert.deepEqual(multiPage,[{used:700,limit:1000,remaining:300,resetsAt:'2027-01-09T00:00:00.000Z'}]);
    assert.deepEqual(mixedCycles,[{used:100,limit:150,remaining:50,resetsAt:null}]);
    assert.deepEqual(expired,[]);
    console.log(JSON.stringify({multiPage,mixedCycles,expired},null,2));
}
main().catch(error => { console.error(error);process.exitCode=1; });
