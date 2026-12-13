const fs = require('node:fs');
const path = require('node:path');
const assert = require('node:assert/strict');

const reference = process.argv[2];
if (!reference) throw new Error('Pass the v0.108.0 source directory.');
const mimo = require(path.join(reference, 'src/shared/providers/mimo/limits.js'));
const fixtures = JSON.parse(fs.readFileSync(path.join(__dirname, 'mimo_quota_fixtures.json'), 'utf8'));

const {amount, currency} = mimo.parseMimoBalance(fixtures.console_balance);
const overage = mimo.parseMimoPlanUsage(fixtures.console_plan);
assert.deepEqual({amount, currency}, {amount:120.25, currency:'CNY'});
assert.deepEqual(overage, {used:1250, limit:1000, usedPercent:100});
console.log(JSON.stringify({consoleBalance:{amount,currency}, consoleMonthlyTokens:overage}, null, 2));
