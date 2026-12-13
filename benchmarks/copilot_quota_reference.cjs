const fs = require('node:fs');
const path = require('node:path');
const assert = require('node:assert/strict');

const reference = process.argv[2];
if (!reference) throw new Error('Pass the v0.108.0 source directory.');
const copilot = require(path.join(reference, 'src/shared/providers/copilot/limits.js'));
const fixtures = JSON.parse(fs.readFileSync(path.join(__dirname, 'copilot_quota_fixtures.json'), 'utf8'));

const parsed = copilot.parseCopilotUsageResponse(fixtures.reference);
const result = {
    premiumUsed: 100 - parsed.premium.percentRemaining,
    premiumLimit: parsed.premium.entitlement,
    premiumReset: copilot.parseQuotaResetDate(parsed.quotaResetDate),
    unlimitedChat: parsed.chat.unlimited,
};
assert.deepEqual(result, {premiumUsed:25, premiumLimit:100, premiumReset:'2027-01-01T00:00:00.000Z', unlimitedChat:true});
console.log(JSON.stringify(result, null, 2));
