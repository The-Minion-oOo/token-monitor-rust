'use strict';

const assert = require('node:assert/strict');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');

function fixtureAuth(email, workspace, secret) {
  const segment = value => Buffer.from(JSON.stringify(value)).toString('base64url');
  return JSON.stringify({
    auth_mode: 'chatgpt',
    tokens: {
      account_id: workspace,
      access_token: secret,
      id_token: `${segment({ alg: 'none' })}.${segment({
        email,
        'https://api.openai.com/auth': { chatgpt_account_id: workspace, chatgpt_plan_type: 'plus' },
      })}.`,
    },
  });
}

async function verify(source, root) {
  const { createCodexAccountService } = require(
    path.join(source, 'src/electron/providers/codex/accountService.js')
  );
  const { liveCodexAuthPath } = require(path.join(source, 'src/shared/providers/codex/systemSwitch.js'));
  const env = { CODEX_HOME: path.join(root, 'live') };
  const userData = path.join(root, 'settings');
  const team = path.join(userData, 'managed-codex-homes', 'fixture-team');
  const expectedLive = path.join(env.CODEX_HOME, 'auth.json');
  const managedAuth = path.join(team, 'auth.json');
  assert.equal(liveCodexAuthPath(env), expectedLive);
  const personal = fixtureAuth('personal@example.invalid', 'fixture-personal', 'generated-personal');
  const managed = fixtureAuth('team@example.invalid', 'fixture-managed', 'generated-team');
  for (const [folder, data] of [[env.CODEX_HOME, personal], [team, managed]]) {
    fs.mkdirSync(folder, { recursive: true });
    fs.writeFileSync(path.join(folder, 'auth.json'), data);
  }

  let accounts = [{
    id: 'fixture-team',
    email: 'team@example.invalid',
    homePath: team,
    workspaceAccountId: 'fixture-team',
    workspaceLabel: 'Fixture team',
  }];
  let failSave = false;
  const unexpected = () => { throw new Error('Unexpected login or network request'); };
  const service = createCodexAccountService({
    env,
    getUserDataPath: () => userData,
    getCodexManagedAccounts: () => accounts,
    setCodexManagedAccounts: value => { accounts = value; },
    saveSettings: () => {
      if (failSave) {
        assert.equal(JSON.parse(fs.readFileSync(expectedLive)).tokens.account_id, 'fixture-team');
        throw new Error('Generated save failure');
      }
    },
    isEnabled: () => false,
    runLogin: unexpected,
    listWorkspaces: unexpected,
    queueLimitInvalidation: unexpected,
  });

  let finish;
  let started;
  const hold = new Promise(resolve => { finish = resolve; });
  const published = new Promise(resolve => { started = resolve; });
  const switching = service.switchSystemAccount('fixture-team', async result => {
    started(result);
    await hold;
  });
  let preserved;
  try {
    const result = await Promise.race([
      published,
      switching.then(result => { throw new Error(`Switch failed before publishing: ${result.error}`); }),
    ]);
    assert.equal(JSON.parse(fs.readFileSync(expectedLive)).tokens.account_id, 'fixture-team');
    assert.equal(fs.readFileSync(managedAuth, 'utf8'), managed);
    const exposed = JSON.stringify(result);
    assert(!/generated-personal|generated-team|authPath|homePath/.test(exposed));
    preserved = accounts.find(account => account.email === 'personal@example.invalid');
    assert.ok(preserved);
    assert.equal(fs.readFileSync(preserved.authPath, 'utf8'), personal);
    assert.match((await service.switchSystemAccount('fixture-team', unexpected)).error, /already in progress/);
  } finally {
    finish();
  }
  assert.equal((await switching).ok, true);
  assert.equal((await service.switchSystemAccount(preserved.id, () => {})).ok, true);
  const returned = fs.readFileSync(expectedLive, 'utf8');
  assert.deepEqual(JSON.parse(returned), JSON.parse(personal));

  const accountIds = accounts.map(account => account.id).sort();
  const savedTeam = fs.readFileSync(managedAuth, 'utf8');
  const savedPersonal = fs.readFileSync(preserved.authPath, 'utf8');
  failSave = true;
  const failed = await service.switchSystemAccount('fixture-team', unexpected);
  assert.equal(failed.ok, false);
  assert.match(failed.error, /Generated save failure/);
  assert.equal(fs.readFileSync(expectedLive, 'utf8'), returned);
  assert.equal(fs.readFileSync(managedAuth, 'utf8'), savedTeam);
  assert.equal(fs.readFileSync(preserved.authPath, 'utf8'), savedPersonal);
  assert.deepEqual(accounts.map(account => account.id).sort(), accountIds);
  return {
    reference_changed_live_profile: true,
    reference_target_unchanged_on_initial_switch: true,
    reference_switched_back: true,
    reference_rejected_overlapping_switch: true,
    reference_restored_failed_switch: true,
  };
}

async function main() {
  assert(process.argv[2], 'Supply the pinned Javis source directory');
  const source = path.resolve(process.argv[2]);
  const version = JSON.parse(fs.readFileSync(path.join(source, 'package.json'))).version;
  assert.equal(version, '0.108.0', 'Use the v0.108.0 source checkout');
  const temporary = fs.realpathSync(os.tmpdir());
  const root = fs.mkdtempSync(path.join(temporary, 'token-monitor-codex-reference-'));
  try {
    console.log(JSON.stringify(await verify(source, root)));
  } finally {
    if (path.dirname(fs.realpathSync(root)) === temporary) {
      fs.rmSync(root, { recursive: true, force: true });
    }
  }
}

main().catch(error => {
  console.error(error);
  process.exitCode = 1;
});
