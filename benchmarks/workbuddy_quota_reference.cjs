const fs = require('node:fs');
const path = require('node:path');
const assert = require('node:assert/strict');

const reference = process.argv[2];
if (!reference) throw new Error('Pass the v0.108.0 source directory.');
const workbuddy = require(path.join(reference, 'src/shared/providers/workbuddy/limits.js'));
const fixture = JSON.parse(fs.readFileSync(path.join(__dirname, 'workbuddy_quota_fixture.json'), 'utf8'));

assert.equal(workbuddy.WORKBUDDY_DEFAULT_ENDPOINT, 'https://copilot.tencent.com');
assert.equal(workbuddy.WORKBUDDY_AI_ENDPOINT, 'https://www.workbuddy.ai');
assert.equal(workbuddy.workbuddyBillingPaths('cn')[0], '/v2/billing/meter/get-user-resource');
assert.equal(workbuddy.workbuddyBillingPaths('ai')[0], '/billing/meter/get-user-resource');
assert.equal(workbuddy.WORKBUDDY_PRODUCT_CODE, 'p_tcaca');

const {used, limit, remaining, resetsAt, resourceCount, window} = workbuddy.parsePersonalUsage(fixture);
const result = {used, limit, remaining, resetsAt, resourceCount, usedPercent:window.usedPercent};
assert.deepEqual(result, {used:60, limit:150, remaining:90, resetsAt:null, resourceCount:2, usedPercent:40});
console.log(JSON.stringify(result, null, 2));
