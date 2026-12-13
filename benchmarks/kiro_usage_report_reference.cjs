const fs = require('node:fs');
const path = require('node:path');
const assert = require('node:assert/strict');

const reference = process.argv[2];
if (!reference) throw new Error('Pass the v0.108.0 source directory.');
process.env.TZ = 'America/Chicago';
const kiro = require(path.join(reference, 'src/shared/providers/kiro/limits.js'));
const fixture = JSON.parse(fs.readFileSync(path.join(__dirname, 'kiro_usage_report_fixtures.json'), 'utf8'));
const observed = new Date('2026-12-15T12:00:00Z');

const result = Object.fromEntries(['estimated', 'legacy'].map((key) => {
    const {creditsUsed, creditsTotal, creditsPercent, resetsAt} = kiro.parseKiroUsage(fixture[key], observed);
    return [key, {creditsUsed, creditsTotal, creditsPercent, resetsAt}];
}));
assert.deepEqual(result, {
    estimated: {creditsUsed:43.75, creditsTotal:1000, creditsPercent:4.375, resetsAt:'2027-01-01T06:00:00.000Z'},
    legacy: {creditsUsed:0, creditsTotal:50, creditsPercent:100, resetsAt:'2027-01-01T06:00:00.000Z'},
});
assert.throws(() => kiro.parseKiroUsage(fixture.model_reply, observed), {status:'unavailable'});
console.log(JSON.stringify(result, null, 2));
