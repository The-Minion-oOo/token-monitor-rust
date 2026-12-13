const assert = require('node:assert/strict');
const path = require('node:path');
const fs = require('node:fs');
const reference = process.argv[2];
if (!reference) throw new Error('Pass the v0.108.0 source directory.');
const {fetchDevinLimits} = require(path.join(reference, 'src/shared/providers/devin/limits.js'));
const fixture = JSON.parse(fs.readFileSync(path.join(__dirname, 'devin_quota_fixtures.json'), 'utf8'));
const expected = {
  current: {Daily: [12,'2027-01-01T00:00:00.000Z'], Weekly: [42,'2027-01-04T00:00:00.000Z'], 'Extra usage balance': [12.34,'USD']},
  nested: {Weekly: [75,'2027-01-04T00:00:00.000Z'], 'Extra usage balance': [70.87,'USD']},
  unallocated: {'Extra usage balance': [0,'USD']},
  boundary: {Daily: [1,null], Weekly: [100,null]},
  legacy_counts: {Daily: [25,null], Weekly: [75,null]},
};
async function main() {
  const output = {};
  for (const [name, body] of Object.entries(fixture)) {
    let quotaCalls = 0;
    const report = await fetchDevinLimits({devinBearerToken:'fixture-devin-bearer', devinOrganization:'org_fixtureA'}, {
      env:{}, now:() => Date.parse('2026-12-31T20:00:00Z'),
      fetch:async (url, options) => {
        assert.equal(options.credentials, 'omit');
        assert.equal(options.headers.Authorization, 'Bearer fixture-devin-bearer');
        assert.equal(options.headers['x-cog-org-id'], 'org_fixtureA');
        if (url === 'https://app.devin.ai/api/org_fixtureA/billing/quota/usage') {
          quotaCalls++;
          return Response.json(body);
        }
        assert.match(url, /^https:\/\/app\.devin\.ai\/api\/(?:users\/current-membership|(?:organizations\/org_fixtureA\/|org_fixtureA\/)?billing\/subscription)$/);
        return new Response(null,{status: 404});
      },
    });
    assert.equal(quotaCalls, 1);
    assert.equal(report.status, 'ok');
    output[name] = Object.fromEntries(report.windows.map(row => [row.label,row.label==='Extra usage balance' ? [row.remaining,row.currency] : [row.usedPercent,row.resetsAt ?? null]]));
    assert.deepEqual(output[name],expected[name]);
  }
  process.stdout.write(JSON.stringify(output,null,2) + '\n');
}
main().catch(error => { console.error(error); process.exitCode = 1; });
