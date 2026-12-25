// Reads the fixture answers with the reader of the original app and compares or writes what it finds.
const assert = require('node:assert/strict');
const path = require('node:path');
const fs = require('node:fs');
const reference = process.argv[2];
if (!reference) throw new Error('Pass the v0.114.0 source directory.');
const {normalizeCodexResetForecast} = require(path.join(reference, 'src/electron/providers/codex/resetForecast.js'));
const file = path.join(__dirname, 'codex_reset_forecast_fixtures.json');
const fixture = JSON.parse(fs.readFileSync(file, 'utf8'));
const read = ({answer}) => {
    const {checkedAt, pageUrl, ...found} = normalizeCodexResetForecast(answer, {checkedAt: fixture.now});
    return Object.fromEntries(Object.entries(found).filter(([, value]) => value !== '' && value !== null));
};
if (process.argv[3] === '--write') {
    for (const row of fixture.cases) row.expected = read(row);
    fs.writeFileSync(file, JSON.stringify(fixture, null, 2) + '\n');
}
for (const row of fixture.cases) assert.deepEqual(read(row), row.expected, row.name);
console.log(`${fixture.cases.length} answers match`);
