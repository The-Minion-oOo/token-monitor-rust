// Works out the windows of OpenCode Go with the original app's code and compares or writes them.
const assert = require('node:assert/strict');
const path = require('node:path');
const fs = require('node:fs');
const reference = process.argv[2];
if (!reference) throw new Error('Pass the v0.114.0 source directory.');
const {buildWindows, DEFAULT_GO_LIMITS} = require(path.join(reference, 'src/shared/providers/opencode/goLimits.js'));
const file = path.join(__dirname, 'opencode_go_local_fixtures.json');
const cases = JSON.parse(fs.readFileSync(file, 'utf8'));
const read = ({now, costs}) => {
    const rows = costs.map(([at, cost]) => ({createdMs: Date.parse(at), cost}));
    return buildWindows(rows, Date.parse(now), DEFAULT_GO_LIMITS)
        .map(({usedPercent, resetsAt, windowMinutes}) => ({usedPercent, resetsAt, windowMinutes}));
};
if (process.argv[3] === '--write') {
    for (const row of cases) row.expected = read(row);
    fs.writeFileSync(file, JSON.stringify(cases, null, 2) + '\n');
}
for (const row of cases) assert.deepEqual(read(row), row.expected, row.name);
console.log(`${cases.length} cases match`);
