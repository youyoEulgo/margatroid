import { t } from '@/i18n';
import type { ConfirmRequest } from '@/lib/confirm';
import type { AgentDatabase, AgentRegistration } from '@/types/protocol';

/** What the sidebar shows for a database before the user asks for details. */
export function databaseWarning(database: AgentDatabase | null | undefined): string {
  if (!database || database.status === 'compatible') return '';
  const version = database.version;
  if (version === null || database.status === 'unavailable')
    return t('The database version could not be read');
  switch (database.status) {
    case 'upgrade_required':
      return t('Database v{version} needs an upgrade to v{current}', {
        version: String(version),
        current: String(database.current_version),
      });
    case 'newer':
      return t('Database v{version} is newer than this host (v{current})', {
        version: String(version),
        current: String(database.current_version),
      });
    case 'unsupported':
      return t('Database v{version} is too old for this host (v{current})', {
        version: String(version),
        current: String(database.current_version),
      });
  }
  return '';
}

/** One in-page dialog explaining a database problem; confirming may upgrade it. */
export interface DatabasePrompt {
  title: string;
  message: string;
  confirmLabel: string;
  /** Confirming migrates the database; otherwise the dialog only reports the problem. */
  upgrade: boolean;
}

/**
 * The versions an upgrade request carries, or null when this host must not ask
 * for one: only `upgrade_required` with a readable version can be migrated, so a
 * newer database is left to a newer host and an unreadable one stays untouched.
 */
export function databaseUpgradeTarget(
  database: AgentDatabase | null | undefined,
): { from: number; to: number } | null {
  if (!database || database.status !== 'upgrade_required') return null;
  const from = database.version;
  if (typeof from !== 'number' || !Number.isSafeInteger(from) || from < 0) return null;
  return { from, to: database.current_version };
}

/** Shared by both upgrade dialogs: what the host does before migrating. */
function upgradeReminder(): string {
  return t(
    'The host backs the database up under backups/ in the workspace management directory first, and older Margatroid versions cannot open the upgraded database.',
  );
}

/** Clicking start on an incompatible Agent explains the problem instead of starting. */
export function databaseStartPrompt(
  name: string,
  database: AgentDatabase | null | undefined,
): DatabasePrompt | null {
  if (!database || database.status === 'compatible') return null;
  const version = database.version;
  const current = String(database.current_version);
  const readable = version !== null;
  switch (database.status) {
    case 'upgrade_required':
      if (readable && databaseUpgradeTarget(database))
        return {
          title: t('Start {name} after upgrading its database?', { name }),
          message: `${t(
            'Its database is v{version}, but this host requires v{current}. Upgrading migrates the database, then the Agent starts.',
            { version: String(version), current },
          )} ${upgradeReminder()}`,
          confirmLabel: t('Upgrade and start'),
          upgrade: true,
        };
      return unreadableDatabasePrompt(name);
    case 'newer':
      return {
        title: t('{name} needs a newer Margatroid', { name }),
        message: readable
          ? t(
              'Its database is v{version}, but this host only knows up to v{current}. Update the host to open this Agent; this host will not downgrade its database.',
              { version: String(version), current },
            )
          : t(
              'Its database is newer than this host (v{current}). Update the host to open this Agent.',
              { current },
            ),
        confirmLabel: t('Close'),
        upgrade: false,
      };
    case 'unsupported':
      return {
        title: t('{name} has a database too old to open', { name }),
        message: readable
          ? t(
              'Its database is v{version}, and this host requires v{current}. This host cannot upgrade that database; migrate it with an intermediate Margatroid version first.',
              { version: String(version), current },
            )
          : t(
              'Its database is older than v{current} and this host cannot upgrade it. Migrate it with an intermediate Margatroid version first.',
              { current },
            ),
        confirmLabel: t('Close'),
        upgrade: false,
      };
    default:
      return unreadableDatabasePrompt(name);
  }
}

/** The three-dot menu upgrades a database on its own and leaves the Agent stopped. */
export function databaseUpgradePrompt(
  name: string,
  database: AgentDatabase | null | undefined,
): DatabasePrompt | null {
  const target = databaseUpgradeTarget(database);
  if (!target || !database) return null;
  return {
    title: t('Upgrade the database of {name}?', { name }),
    message: `${t(
      'Its database is v{version} and will be migrated to v{current}. The Agent stays stopped.',
      { version: String(target.from), current: String(target.to) },
    )} ${upgradeReminder()}`,
    confirmLabel: t('Upgrade database'),
    upgrade: true,
  };
}

function unreadableDatabasePrompt(name: string): DatabasePrompt {
  return {
    title: t('{name} has a database this host cannot read', { name }),
    message: t(
      'The database version is unknown, so this host can neither start nor upgrade it. Check the workspace files and the host logs.',
    ),
    confirmLabel: t('Close'),
    upgrade: false,
  };
}

/**
 * Why a freshly imported Agent must not start yet, or '' when it may start.
 * An imported package can carry an older database, and the host refuses to
 * start one it has to migrate; the user upgrades it explicitly from the sidebar.
 */
export function importedDatabaseNotice(
  name: string,
  database: AgentDatabase | null | undefined,
): string {
  if (!database || database.status === 'compatible') return '';
  const version = database.version;
  const current = String(database.current_version);
  switch (database.status) {
    case 'upgrade_required':
      if (databaseUpgradeTarget(database))
        return t(
          '{name} was imported. Its database is v{version} and needs an upgrade: open the Agent menu in the sidebar, upgrade the database, then start it.',
          { name, version: String(version) },
        );
      return t(
        '{name} was imported, but this host cannot read its database version. Check the workspace files and the host logs, then upgrade it from the Agent menu in the sidebar.',
        { name },
      );
    case 'newer':
      return t(
        '{name} was imported. Its database is newer than this host (v{current}); update Margatroid before starting it.',
        { name, current },
      );
    case 'unsupported':
      return t(
        '{name} was imported. Its database is too old for this host (v{current}); migrate it with an intermediate Margatroid version first.',
        { name, current },
      );
    default:
      return t(
        '{name} was imported, but this host cannot read its database version. Check the workspace files and the host logs before starting it.',
        { name },
      );
  }
}

/** The registration a database operation is bound to. */
export interface DatabaseTarget {
  workspace: string;
  agentId: string;
  nodeName: string | null;
  name: string;
  /** Only a registered normal Agent can be migrated and started by node name. */
  normal: boolean;
  database: AgentDatabase;
}

/**
 * What ShellApp provides: reading the latest registration, the dialog, and the
 * two requests. Everything is re-read after the confirmation, so a sync that
 * changed the version, or a row that disappeared, drops the operation instead of
 * upgrading a different database.
 */
export interface DatabaseHost {
  read(workspace: string, agentId: string): DatabaseTarget | null;
  ask(request: ConfirmRequest): Promise<boolean>;
  upgrade(workspace: string, agentId: string, from: number, to: number): Promise<unknown>;
  start(workspace: string, nodeName: string): Promise<unknown>;
  fail(message: string): void;
}

/** Where a freshly imported registration is read from while the list refreshes. */
export interface RegistrationSource {
  agentId: string;
  read(workspace: string): readonly AgentRegistration[];
  subscribe(listener: () => void): () => void;
  timeoutMs?: number;
}

/**
 * Waits for the refreshed workspace list to carry the imported normal Agent, so
 * a package with an older database is never started on stale metadata.
 */
export function waitForNormalAgent(
  workspace: string,
  nodeName: string,
  source: RegistrationSource,
): Promise<AgentRegistration | null> {
  const find = () =>
    source.read(workspace).find(
      (item) => item.id === source.agentId && item.node_name === nodeName && item.category === 'normal',
    ) ?? null;
  const present = find();
  if (present) return Promise.resolve(present);
  return new Promise<AgentRegistration | null>((resolve) => {
    let settled = false;
    let unsubscribe: (() => void) | null = null;
    const finish = (value: AgentRegistration | null) => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      unsubscribe?.();
      resolve(value);
    };
    const timer = setTimeout(() => finish(null), source.timeoutMs ?? 3000);
    unsubscribe = source.subscribe(() => {
      const hit = find();
      if (hit) finish(hit);
    });
  });
}

export type DatabaseOutcome =
  | 'cancelled'
  | 'unavailable'
  | 'reported'
  | 'stale'
  | 'upgraded'
  | 'unstarted'
  | 'started'
  | 'failed';

function sameTarget(before: DatabaseTarget, after: DatabaseTarget): boolean {
  return (
    sameAgent(before, after) &&
    after.database.status === before.database.status &&
    after.database.version === before.database.version &&
    after.database.current_version === before.database.current_version
  );
}

/** The mapping must still address the same normal Agent before anything is started. */
function sameAgent(before: DatabaseTarget, after: DatabaseTarget): boolean {
  return (
    after.workspace === before.workspace &&
    after.agentId === before.agentId &&
    after.nodeName === before.nodeName &&
    after.normal
  );
}

function detailOf(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

/**
 * Confirms one database upgrade and, when asked, starts the Agent afterwards.
 * Confirming is bound to the versions the dialog described.
 */
export async function confirmAndUpgradeDatabase(
  host: DatabaseHost,
  target: DatabaseTarget,
  andStart: boolean,
): Promise<DatabaseOutcome> {
  const versions = databaseUpgradeTarget(target.database);
  const prompt = andStart
    ? databaseStartPrompt(target.name, target.database)
    : databaseUpgradePrompt(target.name, target.database);
  if (!prompt) return 'unavailable';
  if (!prompt.upgrade || !versions) {
    // This host cannot migrate that database: the dialog only reports why.
    await host.ask({
      title: prompt.title,
      message: prompt.message,
      confirmLabel: prompt.confirmLabel,
      cancelable: false,
    });
    return 'reported';
  }
  // The host migrates and starts one registered normal Agent, addressed by node name.
  if (!target.nodeName || !target.normal) return 'unavailable';
  const confirmed = await host.ask({
    title: prompt.title,
    message: prompt.message,
    confirmLabel: prompt.confirmLabel,
    danger: true,
  });
  if (!confirmed) return 'cancelled';
  const current = host.read(target.workspace, target.agentId);
  if (current === null || !sameTarget(target, current)) return 'stale';
  try {
    await host.upgrade(target.workspace, target.agentId, versions.from, versions.to);
  } catch (error) {
    host.fail(t('Database upgrade failed: {detail}', { detail: detailOf(error) }));
    return 'failed';
  }
  if (!andStart) return 'upgraded';
  // The upgrade can outlive the mapping it started from: only start the same
  // normal Agent the request addressed.
  const after = host.read(target.workspace, target.agentId);
  if (after === null || !sameAgent(target, after) || !after.nodeName) return 'unstarted';
  try {
    await host.start(after.workspace, after.nodeName);
  } catch (error) {
    host.fail(t('Database upgraded, but the Agent did not start: {detail}', { detail: detailOf(error) }));
    return 'failed';
  }
  return 'started';
}
