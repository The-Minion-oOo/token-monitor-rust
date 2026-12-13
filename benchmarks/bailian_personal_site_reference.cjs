const assert = require('node:assert/strict');
const {EventEmitter} = require('node:events');
const path = require('node:path');
const fs = require('node:fs');
const reference = process.argv[2];
if (!reference) throw new Error('Pass the v0.108.0 source directory.');
const {fetchAlibabaLimits} = require(path.join(reference, 'src/shared/providers/alibaba/limits.js'));
const fixture = JSON.parse(fs.readFileSync(path.join(__dirname, 'bailian_personal_site_fixtures.json'), 'utf8'));
async function read(variant, region, site, values) {
    let calls = 0;
    const [report] = await fetchAlibabaLimits({alibabaVariant:variant}, {
        env: {PATH:'/fixture/bin',HOME:'/fixture/home'},
        now: () => Date.parse('2027-01-01T00:00:00Z'),
        platform: 'linux',
        existsSync: path => path === '/fixture/bin/bl',
        fetch: () => {throw new Error('Unexpected console request');},
        execFile(exe,args,_options,callback) {
            calls++;
            assert.equal(exe,'/fixture/bin/bl');
            assert.deepEqual(args,['console','call','--api','zeldaHttp.apikeyMgr./tokenplan/personal/api/v2/usage',
                                   '--data','{}','--console-region',region,'--console-site',site,'--output','json']);
            const child = new EventEmitter();
            child.stdin = {end(){}};
            child.kill = () => {};
            queueMicrotask(() => callback(null,JSON.stringify({Success:true,Data:values})));
            return child;
        },
    });
    assert.equal(calls,1);
    assert.equal(report.source,'cli');
    assert.equal(report.status,'ok');
    assert.equal(report.region,variant);
    return report.windows.map(({usedPercent,resetsAt}) => ({usedPercent,resetsAt}));
}
async function main() {
    const china = await read('cn-personal','cn-beijing','domestic',fixture.china);
    const international = await read('intl-personal','ap-southeast-1','international',fixture.international);
    assert.deepEqual(china,[{usedPercent:50,resetsAt:'2027-01-04T00:00:00.000Z'}]);
    assert.deepEqual(international,[
        {usedPercent:25,resetsAt:'2027-01-01T04:00:00.000Z'},
        {usedPercent:0,resetsAt:null},
    ]);
    console.log(JSON.stringify({china,international},null,2));
}
main().catch(error => {console.error(error);process.exitCode=1;});
