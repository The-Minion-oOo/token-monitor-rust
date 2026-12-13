const assert = require('node:assert/strict');
const path = require('node:path');
const fs = require('node:fs');
const reference = process.argv[2];
if (!reference) throw new Error('Pass the v0.108.0 source directory.');
const {parseGrokBilling} = require(path.join(reference, 'src/shared/providers/grok/limits.js'));
const fixture = JSON.parse(fs.readFileSync(path.join(__dirname, 'grok_quota_fixtures.json'), 'utf8'));
const direct = {
    unified: ['Weekly', 42.5, '2027-01-11T00:00:00.000Z'],
    legacy: ['Monthly', 25, '2027-02-01T00:00:00.000Z'],
};
for (const [key, expected] of Object.entries(direct)) {
    const [actual] = parseGrokBilling(fixture[key]);
    assert.deepEqual([actual.label, actual.usedPercent, actual.resetsAt], expected);
    console.log(key, JSON.stringify(expected));
}
assert.throws(() => parseGrokBilling(fixture.prepaid_only), /no monthly quota/);
