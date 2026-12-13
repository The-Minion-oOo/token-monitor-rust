const fs = require('node:fs');
const path = require('node:path');
const assert = require('node:assert/strict');

const reference = process.argv[2];
if (!reference) throw new Error('Pass the v0.108.0 source directory.');
const cline = require(path.join(reference, 'src/shared/providers/cline/limits.js'));
const fixture = JSON.parse(fs.readFileSync(path.join(__dirname, 'clinepass_quota_fixture.json'), 'utf8'));

assert.equal(cline.CLINE_API_BASE, 'https://api.cline.bot');
assert.equal(cline.USAGE_LIMITS_PATH, '/api/v1/users/me/plan/usage-limits');
assert.deepEqual(cline.parseClineLimits({success:true, data:{limits:[]}}), []);
assert.equal(cline.parseClineLimits({success:true, data:{limits:[{type:'five_hour', percentUsed:'invalid'}]}}), null);

const report = cline.parseClineLimits(fixture);
assert.deepEqual(report, [
    {kind:'session', usedPercent:12.5, resetsAt:'2027-01-01T04:00:00.000Z', windowMinutes:300},
    {kind:'weekly', usedPercent:100, resetsAt:'2027-01-04T00:00:00.000Z', windowMinutes:10080},
    {kind:'billing', label:'Monthly', usedPercent:0, resetsAt:null, windowMinutes:null},
]);
console.log(JSON.stringify(report, null, 2));
