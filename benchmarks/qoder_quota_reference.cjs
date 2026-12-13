const fs = require('node:fs');
const path = require('node:path');
const assert = require('node:assert/strict');
const reference = process.argv[2];
if (!reference) throw new Error('Pass the v0.108.0 source directory.');
const {parseQoderUsage} = require(path.join(reference, 'src/shared/providers/qoder/limits.js'));
const fixture = JSON.parse(fs.readFileSync(path.join(__dirname, 'qoder_quota_fixtures.json'), 'utf8'));
const {windows} = parseQoderUsage(fixture.personal, fixture.team);
const rows = windows.map(({label, used, limit, remaining, usedPercent, resetsAt}) =>
    ({label, used, limit, remaining, usedPercent, resetsAt}));
assert.deepEqual(rows, [
    {label:'Credits',used:25,limit:100,remaining:75,usedPercent:25,resetsAt:'2027-01-01T00:00:00.000Z'},
    {label:'Team credits',used:10,limit:50,remaining:40,usedPercent:20,resetsAt:'2027-01-04T00:00:00.000Z'},
]);
assert.deepEqual(parseQoderUsage(fixture.zero).windows, []);
const [overage] = parseQoderUsage(fixture.overage).windows;
assert.equal(overage.used, 22.5);
assert.equal(overage.limit, 20);
assert.equal(overage.remaining, 0);
console.log(JSON.stringify({rows, overage:{used:overage.used,limit:overage.limit,remaining:overage.remaining}}, null, 2));
