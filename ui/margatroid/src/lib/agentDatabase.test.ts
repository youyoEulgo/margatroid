/// <reference types="node" />
import { strict as assert } from 'node:assert';
import { test } from 'node:test';
import {
  confirmAndUpgradeDatabase,
  databaseStartPrompt,
  databaseUpgradePrompt,
  databaseUpgradeTarget,
  databaseWarning,
  importedDatabaseNotice,
  waitForNormalAgent,
  type DatabaseHost,
  type DatabaseTarget,
} from './agentDatabase';
import type { ConfirmRequest } from './confirm';
import type { AgentDatabase, AgentRegistration } from '../types/protocol';

const compatible: AgentDatabase = { version: 12, current_version: 12, status: 'compatible' };
const upgradable: AgentDatabase = { version: 11, current_version: 12, status: 'upgrade_required' };
const unreadableUpgrade: AgentDatabase = {
  version: null,
  current_version: 12,
  status: 'upgrade_required',
};
const newer: AgentDatabase = { version: 14, current_version: 12, status: 'newer' };
const tooOld: AgentDatabase = { version: 9, current_version: 12, status: 'unsupported' };
const unreadable: AgentDatabase = { version: null, current_version: 12, status: 'unavailable' };

test('only incompatible databases warn, and the warning names both versions', () => {
  assert.equal(databaseWarning(null), '');
  assert.equal(databaseWarning(compatible), '');
  assert.equal(databaseWarning(upgradable), 'Database v11 needs an upgrade to v12');
  assert.equal(databaseWarning(newer), 'Database v14 is newer than this host (v12)');
  assert.equal(databaseWarning(tooOld), 'Database v9 is too old for this host (v12)');
  assert.equal(databaseWarning(unreadable), 'The database version could not be read');
  assert.equal(databaseWarning(unreadableUpgrade), 'The database version could not be read');
});

test('a compatible database starts directly without a dialog', () => {
  assert.equal(databaseStartPrompt('Assistant', compatible), null);
  assert.equal(databaseStartPrompt('Assistant', null), null);
  assert.equal(databaseUpgradePrompt('Assistant', compatible), null);
  assert.equal(databaseUpgradeTarget(compatible), null);
});

test('upgrade_required offers one upgrade carrying the versions it read', () => {
  assert.deepEqual(databaseUpgradeTarget(upgradable), { from: 11, to: 12 });
  const start = databaseStartPrompt('Idle Agent', upgradable);
  assert.ok(start?.upgrade);
  assert.equal(start.confirmLabel, 'Upgrade and start');
  assert.equal(start.title, 'Start Idle Agent after upgrading its database?');
  assert.match(start.message, /v11/);
  assert.match(start.message, /v12/);
  // Both upgrade dialogs promise the backup and warn that it cannot be undone.
  assert.match(start.message, /backs the database up under backups\//);
  assert.match(start.message, /older Margatroid versions cannot open/);
  const menu = databaseUpgradePrompt('Idle Agent', upgradable);
  assert.ok(menu?.upgrade);
  assert.equal(menu.confirmLabel, 'Upgrade database');
  assert.equal(menu.title, 'Upgrade the database of Idle Agent?');
  assert.match(menu.message, /stays stopped/);
  assert.match(menu.message, /backs the database up under backups\//);
  assert.match(menu.message, /older Margatroid versions cannot open/);
});

test('a newer database tells the user to update the host and offers no upgrade', () => {
  const start = databaseStartPrompt('Idle Agent', newer);
  assert.ok(start && !start.upgrade);
  assert.equal(start.confirmLabel, 'Close');
  assert.equal(start.title, 'Idle Agent needs a newer Margatroid');
  assert.match(start.message, /Update the host/);
  assert.equal(databaseUpgradePrompt('Idle Agent', newer), null);
  assert.equal(databaseUpgradeTarget(newer), null);
});

test('a too old or unreadable database offers no upgrade anywhere', () => {
  for (const database of [tooOld, unreadable, unreadableUpgrade]) {
    assert.equal(databaseUpgradePrompt('Idle Agent', database), null);
    assert.equal(databaseUpgradeTarget(database), null);
    const start = databaseStartPrompt('Idle Agent', database);
    assert.ok(start && !start.upgrade);
    assert.equal(start.confirmLabel, 'Close');
  }
  const old = databaseStartPrompt('Idle Agent', tooOld)!;
  assert.equal(old.title, 'Idle Agent has a database too old to open');
  assert.match(old.message, /intermediate Margatroid version/);
  const unknown = databaseStartPrompt('Idle Agent', unreadable)!;
  assert.equal(unknown.title, 'Idle Agent has a database this host cannot read');
  assert.match(unknown.message, /workspace files and the host logs/);
});

function hostFor(
  target: DatabaseTarget,
  options: {
    confirm?: boolean;
    current?: DatabaseTarget | null | (DatabaseTarget | null)[];
    failUpgrade?: Error;
    failStart?: Error;
  } = {},
) {
  const asked: ConfirmRequest[] = [];
  const upgraded: unknown[][] = [];
  const started: unknown[][] = [];
  const failures: string[] = [];
  const queue = Array.isArray(options.current) ? [...options.current] : null;
  const host: DatabaseHost = {
    read: () => {
      if (queue) return queue.length > 1 ? queue.shift()! : queue[0]!;
      return options.current === undefined ? target : (options.current as DatabaseTarget | null);
    },
    ask: (request) => {
      asked.push(request);
      return Promise.resolve(options.confirm ?? true);
    },
    upgrade: (workspace, agentId, from, to) => {
      upgraded.push([workspace, agentId, from, to]);
      return options.failUpgrade ? Promise.reject(options.failUpgrade) : Promise.resolve();
    },
    start: (workspace, nodeName) => {
      started.push([workspace, nodeName]);
      return options.failStart ? Promise.reject(options.failStart) : Promise.resolve();
    },
    fail: (message) => failures.push(message),
  };
  return { host, asked, upgraded, started, failures };
}

const target: DatabaseTarget = {
  workspace: '/demo',
  agentId: 'stopped-1',
  nodeName: 'idle',
  name: 'Idle Agent',
  normal: true,
  database: upgradable,
};

test('declining the dialog leaves the database untouched', async () => {
  const fake = hostFor(target, { confirm: false });
  assert.equal(await confirmAndUpgradeDatabase(fake.host, target, true), 'cancelled');
  assert.equal(fake.asked.length, 1);
  assert.equal(fake.asked[0]?.confirmLabel, 'Upgrade and start');
  assert.deepEqual(fake.upgraded, []);
  assert.deepEqual(fake.started, []);
});

test('a database that changed while the dialog was open is not upgraded', async () => {
  const moved: DatabaseTarget = {
    ...target,
    database: { version: 11, current_version: 13, status: 'upgrade_required' },
  };
  for (const current of [moved, null]) {
    const fake = hostFor(target, { current });
    assert.equal(await confirmAndUpgradeDatabase(fake.host, target, false), 'stale');
    assert.equal(fake.asked.length, 1);
    assert.deepEqual(fake.upgraded, []);
    assert.deepEqual(fake.started, []);
    assert.deepEqual(fake.failures, []);
  }
});

test('the menu upgrade keeps the Agent stopped and reports failures', async () => {
  const upgraded = hostFor(target);
  assert.equal(await confirmAndUpgradeDatabase(upgraded.host, target, false), 'upgraded');
  assert.deepEqual(upgraded.upgraded, [['/demo', 'stopped-1', 11, 12]]);
  assert.deepEqual(upgraded.started, []);
  assert.equal(upgraded.asked[0]?.confirmLabel, 'Upgrade database');

  const failing = hostFor(target, { failUpgrade: new Error('disk full') });
  assert.equal(await confirmAndUpgradeDatabase(failing.host, target, false), 'failed');
  assert.deepEqual(failing.failures, ['Database upgrade failed: disk full']);
  assert.deepEqual(failing.started, []);
});

test('upgrade and start only starts the same normal Agent it upgraded', async () => {
  const both = hostFor(target);
  assert.equal(await confirmAndUpgradeDatabase(both.host, target, true), 'started');
  assert.deepEqual(both.upgraded, [['/demo', 'stopped-1', 11, 12]]);
  assert.deepEqual(both.started, [['/demo', 'idle']]);
  assert.deepEqual(both.failures, []);

  const startFailed = hostFor(target, { failStart: new Error('driver missing') });
  assert.equal(await confirmAndUpgradeDatabase(startFailed.host, target, true), 'failed');
  assert.deepEqual(startFailed.upgraded, [['/demo', 'stopped-1', 11, 12]]);
  assert.deepEqual(startFailed.failures, [
    'Database upgraded, but the Agent did not start: driver missing',
  ]);
});

test('an upgrade that outlives its mapping never starts a different Agent', async () => {
  // The first read survives the dialog, the second one follows the upgrade.
  const cases: (DatabaseTarget | null)[] = [
    null,
    { ...target, nodeName: 'other' },
    { ...target, agentId: 'other-1' },
    { ...target, workspace: '/elsewhere' },
    { ...target, normal: false },
  ];
  for (const after of cases) {
    const fake = hostFor(target, { current: [target, after] });
    assert.equal(await confirmAndUpgradeDatabase(fake.host, target, true), 'unstarted', JSON.stringify(after));
    // The upgrade ran, but no start was sent for the changed mapping.
    assert.deepEqual(fake.upgraded, [['/demo', 'stopped-1', 11, 12]]);
    assert.deepEqual(fake.started, []);
    assert.deepEqual(fake.failures, []);
  }
  // A database that became compatible during the upgrade is the same Agent.
  const moved = hostFor(target, {
    current: [target, { ...target, database: compatible }],
  });
  assert.equal(await confirmAndUpgradeDatabase(moved.host, target, true), 'started');
  assert.deepEqual(moved.started, [['/demo', 'idle']]);
});

test('a start without a node name or an unreadable version never sends a request', async () => {
  const noNode = hostFor({ ...target, nodeName: null });
  assert.equal(await confirmAndUpgradeDatabase(noNode.host, { ...target, nodeName: null }, true), 'unavailable');
  assert.equal(noNode.asked.length, 0);
  assert.deepEqual(noNode.upgraded, []);

  // A temporary Agent has no node name, so the menu cannot upgrade it either.
  const menuNoNode = hostFor({ ...target, nodeName: null });
  assert.equal(
    await confirmAndUpgradeDatabase(menuNoNode.host, { ...target, nodeName: null }, false),
    'unavailable',
  );
  assert.equal(menuNoNode.asked.length, 0);
  assert.deepEqual(menuNoNode.upgraded, []);

  const unreadableTarget = hostFor({ ...target, database: newer });
  assert.equal(await confirmAndUpgradeDatabase(unreadableTarget.host, { ...target, database: newer }, true), 'reported');
  // The problem is reported with an acknowledging button, not a choice.
  assert.equal(unreadableTarget.asked.length, 1);
  assert.equal(unreadableTarget.asked[0]?.cancelable, false);
  assert.equal(unreadableTarget.asked[0]?.confirmLabel, 'Close');
  assert.deepEqual(unreadableTarget.upgraded, []);
  assert.deepEqual(unreadableTarget.started, []);
});

test('an imported package with an old database guides to the sidebar instead of starting', () => {
  // A compatible database and an unknown one may start as before.
  assert.equal(importedDatabaseNotice('Idle Agent', compatible), '');
  assert.equal(importedDatabaseNotice('Idle Agent', null), '');
  assert.equal(importedDatabaseNotice('Idle Agent', undefined), '');

  const upgrade = importedDatabaseNotice('Idle Agent', upgradable);
  assert.match(upgrade, /Idle Agent was imported/);
  assert.match(upgrade, /v11/);
  assert.match(upgrade, /Agent menu in the sidebar/);

  const future = importedDatabaseNotice('Idle Agent', newer);
  assert.match(future, /newer than this host \(v12\)/);
  assert.match(future, /update Margatroid/);

  const old = importedDatabaseNotice('Idle Agent', tooOld);
  assert.match(old, /too old for this host \(v12\)/);
  assert.match(old, /intermediate Margatroid version/);

  const unknownVersion = importedDatabaseNotice('Idle Agent', unreadable);
  assert.match(unknownVersion, /cannot read its database version/);
  const halfRead = importedDatabaseNotice('Idle Agent', unreadableUpgrade);
  assert.match(halfRead, /Agent menu in the sidebar/);
});

function registration(node_name: string | null, category: string, database: AgentDatabase) {
  return {
    id: `reg-${node_name ?? category}`,
    parent_node: '/demo',
    node_name,
    alias: null,
    category,
    tool_path: '/tools/assistant/main.lua',
    tool_arguments: {},
    previous_node_name: null,
    previous_alias: null,
    database,
  } as AgentRegistration;
}

test('the import waits for the refreshed registration and ignores other rows', async () => {
  const listeners: (() => void)[] = [];
  let rows: AgentRegistration[] = [];
  const source = {
    agentId: 'reg-idle',
    read: () => rows,
    subscribe: (listener: () => void) => {
      listeners.push(listener);
      return () => listeners.splice(listeners.indexOf(listener), 1);
    },
    timeoutMs: 20,
  };

  // A row that is already listed resolves without waiting.
  rows = [registration('idle', 'normal', compatible)];
  assert.equal((await waitForNormalAgent('/demo', 'idle', source))?.node_name, 'idle');
  assert.equal(listeners.length, 0);

  // Rows appear only after the workspace refresh arrives.
  rows = [{ ...registration('idle', 'normal', compatible), id: 'old-registration' }];
  const pending = waitForNormalAgent('/demo', 'idle', source);
  assert.equal(listeners.length, 1);
  // A temporary or archived row with that name is not the imported normal Agent.
  rows = [registration('idle', 'temporary', upgradable)];
  listeners.forEach((listener) => listener());
  rows = [registration('idle', 'archived', upgradable), registration('other', 'normal', compatible)];
  listeners.forEach((listener) => listener());
  rows = [...rows, registration('idle', 'normal', upgradable)];
  listeners.forEach((listener) => listener());
  const found = await pending;
  assert.equal(found?.node_name, 'idle');
  assert.equal(found?.database.status, 'upgrade_required');
  assert.equal(listeners.length, 0);

  // A refresh that never carries the row gives up instead of starting blind.
  rows = [];
  assert.equal(await waitForNormalAgent('/demo', 'idle', source), null);
});
