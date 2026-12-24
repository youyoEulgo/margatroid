import { computed, ref } from 'vue';
import { defineStore } from 'pinia';
import {
  parseServerMessage,
  isAgentConfigDocument,
  isAgentBlockDocument,
  type AgentBlockDocument,
  type AgentConfigDocument,
  isRecord,
  isBasicAgentMessage,
  isRequestAgentMessage,
  type AgentMessage,
  type AgentState,
  type ClientInfo,
  type ClientMessage,
  type ServerMessage,
  type ToolCall,
  type WorkspaceConfig,
  type WorkspaceInfo,
  type WorkspaceReference,
  type UserImage,
  type WorkspaceSnapshot,
  type AgentInfo,
  type AgentUiBundle,
  type TaskSnapshot,
  type AgentTool,
  type AgentTag,
  type AgentLogRecord,
  type AgentMclRecord,
  type RangeQuery,
  type AgentTokenUsage,
  type ProtocolError,
  type BasicAgentMessage,
  type RequestAgentMessage,
  type BlockSnapshotsData,
  type ResourceType,
} from '@/types/protocol';
import { randomId } from '@/lib/id';
import { parseModelRoutes } from '@/lib/modelConfig';
import {
  driverErrorNotifications,
  driverErrorNotice,
  driverPhase,
  type DriverErrorNotification,
} from '@/lib/driverState';

function normalizeTag(value: unknown): AgentTag | null {
  return isRecord(value) ? (value as AgentTag) : null;
}

export type ConnectionStatus = 'offline' | 'connecting' | 'online';
const COMMAND_RESULT: Partial<Record<ClientMessage['type'], ServerMessage['type']>> = {
  'workspace.create': 'workspace.create.result',
  'workspace.delete': 'workspace.delete.result',
  'workspace.rename': 'workspace.rename.result',
  'agent.rename': 'agent.rename.result',
  'agent.start': 'agent.start.result',
  'agent.stop': 'agent.stop.result',
  'agent.archive': 'agent.archive.result',
  'agent.turn.abort': 'agent.turn.abort.result',
  'model.config.update': 'model.config.update.result',
  'agent.message.send': 'agent.message.send.result',
  'agent.evaluate': 'agent.evaluate.result',
  'agent.config.get': 'agent.config.get.result',
  'agent.config.read': 'agent.config.read.result',
  'agent.config.update': 'agent.config.update.result',
  'agent.wrapper.set': 'agent.wrapper.set.result',
  'agent.config.set': 'agent.config.set.result',
  'agent.config.delete': 'agent.config.delete.result',
  'agent.model.set': 'agent.model.set.result',
  'agent.block.create': 'agent.block.create.result',
  'agent.block.set': 'agent.block.set.result',
  'agent.block.read': 'agent.block.read.result',
  'agent.block.edit': 'agent.block.edit.result',
  'agent.block.append': 'agent.block.append.result',
  'agent.block.snapshot': 'agent.block.snapshot.result',
  'agent.block.snapshots': 'agent.block.snapshots.result',
  'agent.block.restore': 'agent.block.restore.result',
  'agent.turn.start': 'agent.turn.start.result',
  'agent.turn.finish': 'agent.turn.finish.result',
  'agent.driver.send': 'agent.driver.send.result',
  'agent.tool.import': 'agent.tool.import.result',
  'agent.tool.call': 'agent.tool.call.result',
};
export type MessageRole = 'system' | 'user' | 'assistant' | 'tool' | 'tag' | 'record';
export interface ToolResult {
  content: string;
  failed: boolean;
  images?: UserImage[];
}
export interface ConversationEntry {
  key: string;
  id: string;
  workspaceKey: string;
  agent: string;
  role: MessageRole;
  thinking: string;
  content: string;
  toolCalls: ToolCall[];
  failed: boolean;
  images?: UserImage[];
  timestamp: number;
  kind: string;
  payload: unknown;
  source: string | null;
  messageType: string | null;
  sequence: number | null;
  toolCallId: string | null;
  toolName: string | null;
  tag?: AgentTag | null;
  toolResults?: Map<string, ToolResult>;
}
export interface RuntimeLog {
  key: string;
  timestamp: number;
  level: string;
  target: string;
  message: string;
  fields: { name: string; value: string }[];
}
interface StreamEntry extends ConversationEntry {
  tag?: AgentTag | null;
  lastSequence: bigint;
  completed: boolean;
  frozen: boolean;
}
interface MemoryView {
  address: string;
  workspace: string;
  identity: string | null;
  connection: number;
  messages: BasicAgentMessage[];
  entries: ConversationEntry[];
  limit: number;
  loading: boolean;
  pending: boolean;
  loaded: boolean;
  error: string;
  requestId: string | null;
}
export interface DriverNotification {
  id: string;
  timestamp: number;
  value: unknown;
}
const MEMORY_PAGE_SIZE = 50;
const MEMORY_MAX_WINDOW = 5000;
const MAX_NOTIFICATIONS = 50;
interface Target {
  workspace: string;
  agent: string;
}
export interface AgentUsageSnapshot {
  address: string;
  identity: string;
  revision: bigint;
  usage: AgentTokenUsage;
}
interface PendingCommand {
  resolve: (value: unknown) => void;
  reject: (error: Error) => void;
  timeout: ReturnType<typeof setTimeout>;
  target?: Target;
  identity?: string | null;
  connection: number;
  routeRevision?: number;
  read?: boolean;
  turn?: string;
  expectedType?: ServerMessage['type'];
}
interface QueryContext extends Target {
  identity: string | null;
  connection: number;
  timeWindow?: number;
}
interface AbortGuard extends Target {
  id: string;
  identity: string | null;
  turn: string;
  failed: boolean;
  streamKeys: Set<string>;
}
export type TreeStatus = 'stopped' | 'running' | 'error';
export interface SidebarAgent {
  key: string;
  id: string | null;
  name: string;
  driver: string;
  status: TreeStatus;
  reason: string;
  active: boolean;
  depth: number;
  creator: { address: string; task_id: string } | null;
  children: SidebarAgent[];
  category?: 'normal' | 'temporary' | 'archived';
  nodeName?: string | null;
  registrationId?: string;
  running?: boolean;
}
export interface SidebarWorkspace {
  key: string;
  name: string;
  path: string;
  address: string;
  projectRoot: string;
  status: TreeStatus;
  lifecycle: string;
  reason: string;
  active: boolean;
  expanded: boolean;
  agents: SidebarAgent[];
}
export interface SidebarModel {
  workspaces: SidebarWorkspace[];
  selectedKey: string;
}
const MAX_LOGS = 500;
export function workspaceKey(workspace: WorkspaceReference): string {
  return typeof workspace === 'string' ? workspace : workspace.id;
}
export function resourceName(resource: string): string {
  return resource.split('/').pop()?.split(':')[0] || resource;
}
export function workspaceAddressFromPath(path: string): string | null {
  const match = /(?:^|\/)workspaces\/([^/]+)\/([^/]+)\/([^/]+)\/workspace\.yaml$/u.exec(
    path.replace(/\\/gu, '/'),
  );
  return match ? `workspace:${match[1]}/${match[2]}:${match[3]}` : null;
}
export function workspaceDisplayName(
  definition: { name?: string },
  path: string,
  address?: string | null,
): string {
  if (definition.name) return definition.name;
  const source = address ?? workspaceAddressFromPath(path);
  if (source?.startsWith('workspace:')) {
    const body = source.slice('workspace:'.length);
    return body.split('/').slice(1).join('/').split(':')[0] || body;
  }
  return resourceName(path);
}
function decodeMessage(
  message: AgentMessage,
): Pick<
  ConversationEntry,
  | 'role'
  | 'thinking'
  | 'content'
  | 'toolCalls'
  | 'failed'
  | 'images'
  | 'toolCallId'
  | 'toolName'
  | 'tag'
> {
  switch (message.type) {
    case 'system':
    case 'user':
      return {
        role: message.type,
        thinking: '',
        content: message.content,
        toolCalls: [],
        failed: false,
        images: message.type === 'user' ? message.data : undefined,
        toolCallId: null,
        toolName: null,
        tag: normalizeTag(message.tag),
      };
    case 'assistant':
      return {
        role: 'assistant',
        thinking: message.reasoning ?? '',
        content: message.content ?? '',
        toolCalls: message.tool_calls ?? [],
        failed: false,
        toolCallId: null,
        toolName: null,
        tag: normalizeTag(message.tag),
      };
    case 'tool_call':
      return {
        role: 'tool',
        thinking: '',
        content: message.content,
        toolCalls: [],
        failed: message.failed,
        images: message.data,
        toolCallId: message.tool_call_id,
        toolName: message.tool_name,
        tag: normalizeTag(message.tag),
      };
  }
}
function requestIdOfMessage(message: unknown): string | null {
  if (!isRecord(message) || message.type !== 'assistant') return null;
  return typeof message.request_id === 'string' && message.request_id
    ? message.request_id
    : null;
}
function requestIdOfEntry(entry: ConversationEntry): string | null {
  return requestIdOfMessage(entry.payload) ?? (entry.id && entry.kind === 'stream' ? entry.id : null);
}
function messageTime(value: unknown): number {
  return typeof value === 'number' && Number.isSafeInteger(value) && value > 0 && value <= 8.64e15
    ? value
    : 0;
}

// Window offsets move on every append once the window fills. Reuse one key per
// occurrence, including duplicate messages, and hand off live keys to saved replies.
function entriesFromMessages(view: MemoryView, messages: BasicAgentMessage[]): ConversationEntry[] {
  function identity(message: BasicAgentMessage): string {
    if (message.type === 'assistant' && message.request_id) return `reply:${message.request_id}`;
    if (message.type === 'tool_call') return `tool:${message.tool_call_id}`;
    return `${message.type}:${message.content ?? ''}`;
  }
  const oldKeys = new Map<string, string[]>();
  for (let i = 0; i < view.messages.length; i++) {
    const id = identity(view.messages[i]!);
    const keys = oldKeys.get(id) ?? [];
    keys.push(view.entries[i]!.key);
    oldKeys.set(id, keys);
  }
  const newCounts = new Map<string, number>();
  for (const message of messages) {
    const id = identity(message);
    newCounts.set(id, (newCounts.get(id) ?? 0) + 1);
  }
  // A Block window slides from the head, so if duplicates shrink the surviving
  // occurrences are the newest ones; otherwise existing occurrences come first
  // and newly appended tails get fresh keys. Every occurrence keeps its own key.
  const available = new Map<string, string[]>();
  for (const [id, keys] of oldKeys) {
    const count = newCounts.get(id) ?? 0;
    if (!count) continue;
    available.set(id, count < keys.length ? keys.slice(keys.length - count) : [...keys]);
  }
  const used = new Set<string>();
  return messages.map((message) => {
    const id = requestIdOfMessage(message) ?? '';
    let key = available.get(identity(message))?.shift() ?? (id ? `${view.address}:${id}` : '');
    if (!key || used.has(key)) key = `view:${randomId()}`;
    used.add(key);
    return {
      ...decodeMessage(message), key, id, workspaceKey: view.workspace, agent: view.address,
      timestamp: messageTime(message.tag?.created_at_ms), kind: 'message', payload: message, source: null,
      messageType: message.type, sequence: null,
    };
  });
}
function mergeToolResults(entries: ConversationEntry[]): ConversationEntry[] {
  // IDs are unique within a call batch, not across a conversation. Pair only
  // adjacent results, keeping a window that starts mid-batch readable.
  const merged: ConversationEntry[] = [];
  let pending: Set<string> | undefined;
  let batch: ConversationEntry | undefined;
  for (const entry of entries) {
    if (entry.role !== 'tool') {
      batch = entry.role === 'assistant' && entry.toolCalls.length ? { ...entry } : undefined;
      pending = batch ? new Set(batch.toolCalls.map((call) => call.id)) : undefined;
      merged.push(batch ?? entry);
    } else if (batch && entry.toolCallId && pending?.delete(entry.toolCallId)) {
      batch.toolResults ??= new Map();
      batch.toolResults.set(entry.toolCallId, {
        content: entry.content,
        failed: entry.failed,
        images: entry.images,
      });
    } else merged.push(entry);
  }
  return merged;
}
export function latestContextTokens(
  messages: readonly (BasicAgentMessage | ConversationEntry)[] | undefined,
): number | null {
  // A reasoning/text chunk has no usage yet. Only a reported measurement
  // supersedes the previous one in this Agent's current view.
  if (!messages) return null;
  for (let i = messages.length - 1; i >= 0; i--) {
    const row = messages[i]!;
    const message = 'payload' in row ? row.payload : row;
    if (!isRecord(message) || message.type !== 'assistant') continue;
    const usage = message.usage;
    if (
      isRecord(usage) &&
      typeof usage.input_tokens === 'number' &&
      Number.isFinite(usage.input_tokens) &&
      usage.input_tokens >= 0 &&
      typeof usage.output_tokens === 'number' &&
      Number.isFinite(usage.output_tokens) &&
      usage.output_tokens >= 0
    ) return usage.input_tokens + usage.output_tokens;
  }
  return null;
}

export function buildWorkspaceSidebar(
  snapshots: WorkspaceSnapshot[],
  states: AgentState[],
  selectedKey: string,
  selectedAgent: string | null,
): SidebarModel {
  return {
    selectedKey,
    workspaces: snapshots.map((workspace) => {
      const workspaceStates = states.filter(
        (candidate) => workspaceKey(candidate.workspace) === workspace.address,
      );
      const normalRegistrations = workspace.agents.filter(
        (agent) => agent.category === 'normal' && agent.node_name !== null,
      );
      const normalNodeAddresses = new Set(
        normalRegistrations.map((agent) => `${agent.parent_node}/${agent.node_name}`),
      );
      const tempRegistrations = workspace.agents.filter((agent) => agent.category === 'temporary');
      type Entry = {
        registration: (typeof workspace.agents)[number] | null;
        nodeAddress: string | null;
        state: AgentState | null;
      };
      const entries: Entry[] = normalRegistrations.map((registration) => {
        const nodeAddress = `${registration.parent_node}/${registration.node_name}`;
        return {
          registration,
          nodeAddress,
          state: workspaceStates.find((state) => state.agent === nodeAddress) ?? null,
        };
      });
      const usedTemporaryStates = new Set<string>();
      for (const registration of tempRegistrations) {
        const state = workspaceStates.find(
          (candidate) =>
            !normalNodeAddresses.has(candidate.agent) &&
            !usedTemporaryStates.has(candidate.agent) &&
            (candidate.agent.includes(registration.id) ||
              registration.id.includes(resourceName(candidate.agent))),
        );
        if (!state) continue;
        usedTemporaryStates.add(state.agent);
        entries.push({ registration, nodeAddress: state.agent, state });
      }
      for (const state of workspaceStates) {
        if (normalNodeAddresses.has(state.agent) || usedTemporaryStates.has(state.agent)) continue;
        entries.push({ registration: null, nodeAddress: state.agent, state });
      }
      const registrations = entries;
      const rows: SidebarAgent[] = entries.map(({ registration, nodeAddress, state }) => ({
        key: nodeAddress ?? registration?.id ?? '',
        id: nodeAddress,
        name:
          registration?.alias?.trim() ||
          registration?.node_name ||
          registration?.previous_alias?.trim() ||
          registration?.previous_node_name ||
          (nodeAddress ? resourceName(nodeAddress) : 'temporary'),
        driver: registration?.tool_path ?? '',
        status: state
          ? state.status === 'running'
            ? 'running'
            : state.status === 'starting' || state.status === 'closing'
              ? 'stopped'
              : 'error'
          : 'stopped',
        reason: state?.error?.message ?? '',
        active: nodeAddress !== null && nodeAddress === selectedAgent,
        depth: 0,
        creator: state?.creator ?? null,
        children: [],
        category: registration?.category ?? 'temporary',
        nodeName: registration?.node_name ?? null,
        registrationId: registration?.id,
        running: !!state,
      }));
      const byNode = new Map<string, SidebarAgent>();
      registrations.forEach(({ nodeAddress }, index) => {
        if (nodeAddress) byNode.set(nodeAddress, rows[index]!);
      });
      const roots: SidebarAgent[] = [];
      registrations.forEach(({ registration, state }, index) => {
        const row = rows[index]!;
        const parentNode = registration?.parent_node ?? state?.creator?.address ?? null;
        const parent =
          parentNode === null || parentNode === workspace.address
            ? null
            : (byNode.get(parentNode) ?? null);
        if (parent && parent !== row) parent.children.push(row);
        else roots.push(row);
      });
      const agents: SidebarAgent[] = [];
      const append = (row: SidebarAgent, depth: number) => {
        row.depth = depth;
        agents.push(row);
        for (const child of row.children) append(child, depth + 1);
      };
      for (const row of roots) append(row, 0);
      const reason = agents.find((agent) => agent.reason)?.reason ?? '';
      return {
        key: workspace.address,
        name: workspace.alias?.trim() || workspace.address.split('/').pop() || workspace.address,
        path: workspace.address,
        address: workspace.address,
        projectRoot: workspace.project_root,
        status: reason ? 'error' : agents.some((agent) => agent.running) ? 'running' : 'stopped',
        lifecycle: workspace.status,
        reason,
        active: workspace.address === selectedKey,
        expanded: true,
        agents,
      };
    }),
  };
}
export function buildSidebarModel(
  definitions: WorkspaceConfig[],
  runtime: WorkspaceInfo[],
  states: AgentState[],
  failures: Map<string, { message: string }>,
  expanded: Set<string>,
  selectedKey: string,
  selectedAgent: string | null,
): SidebarModel {
  return {
    selectedKey,
    workspaces: definitions.map((definition) => {
      const instance = runtime.find((candidate) => candidate.definition_path === definition.path);
      const ownedStates = instance
        ? states.filter((state) => workspaceKey(state.workspace) === instance.id)
        : [];
      const advertised = [
        ...new Set([...(instance?.agents ?? []), ...ownedStates.map((state) => state.agent)]),
      ];
      const rows = definition.cache.agents.map((member) => ({
        name: member.name,
        driver: member.driver,
        id: advertised.find((id) => resourceName(id) === member.name) ?? null,
      }));
      for (const id of advertised)
        if (!rows.some((row) => row.id === id))
          rows.push({ id, name: resourceName(id), driver: '' });
      const rowsByAddress = new Map<string, SidebarAgent>();
      const agentRows: SidebarAgent[] = rows.map((member) => {
        const state = ownedStates.find((candidate) => candidate.agent === member.id);
        const memberFailure = instance?.member_failures?.find(
          (failure) =>
            failure.agent === member.id ||
            failure.agent === member.name ||
            resourceName(failure.agent) === member.name,
        )?.error;
        const reason =
          memberFailure ||
          state?.error?.message ||
          (instance && member.id ? failures.get(`${instance.id}:${member.id}`)?.message : '') ||
          '';
        const row: SidebarAgent = {
          ...member,
          key: member.id ?? member.name,
          reason,
          status: reason ? 'error' : state?.status === 'running' ? 'running' : 'stopped',
          active:
            definition.path === selectedKey && member.id !== null && member.id === selectedAgent,
          depth: 0,
          creator: state?.creator ?? null,
          children: [],
        };
        if (row.id) rowsByAddress.set(row.id, row);
        return row;
      });
      const rootRows: SidebarAgent[] = [];
      for (const row of agentRows) {
        const parentAddress = row.creator?.address;
        const parent =
          parentAddress && parentAddress !== instance?.id ? rowsByAddress.get(parentAddress) : null;
        if (parent && parent !== row) parent.children.push(row);
        else rootRows.push(row);
      }
      const agents: SidebarAgent[] = [];
      const appendAgent = (row: SidebarAgent, depth: number) => {
        row.depth = depth;
        agents.push(row);
        for (const child of row.children) appendAgent(child, depth + 1);
      };
      for (const row of rootRows) appendAgent(row, 0);
      const reason =
        agents.find((agent) => agent.reason)?.reason ||
        instance?.error?.message ||
        instance?.member_failures?.[0]?.error ||
        (instance?.status === 'error' ? 'Workspace error' : '');
      const status: TreeStatus = reason
        ? 'error'
        : instance?.status === 'running' && agents.every((agent) => agent.status === 'running')
          ? 'running'
          : 'stopped';
      return {
        key: definition.path,
        path: definition.path,
        address: instance?.id ?? '',
        name: workspaceDisplayName(definition.cache, definition.path, instance?.id),
        projectRoot: definition.cache.project_root,
        status,
        lifecycle: instance?.status ?? 'stopped',
        reason,
        agents,
        active: definition.path === selectedKey,
        expanded: expanded.has(definition.path),
      };
    }),
  };
}
function defaultEndpoint(): string {
  return typeof window === 'undefined'
    ? 'ws://127.0.0.1:3939/ws'
    : `${window.location.protocol === 'https:' ? 'wss:' : 'ws:'}//${window.location.host}/ws`;
}
function normalizeEndpoint(raw: string): string {
  let value = raw.trim();
  if (!value) throw new Error('Daemon URL is required');
  if (!value.includes('://')) value = `ws://${value}`;
  const url = new URL(value);
  if (url.protocol === 'http:') url.protocol = 'ws:';
  if (url.protocol === 'https:') url.protocol = 'wss:';
  if (!['ws:', 'wss:'].includes(url.protocol))
    throw new Error('Daemon URL must use ws:// or wss://');
  if (url.pathname === '/') url.pathname = '/ws';
  return url.toString();
}

function serializeClientMessage(value: unknown): string {
  const rawJson = (JSON as unknown as { rawJSON?: (raw: string) => unknown }).rawJSON;
  return JSON.stringify(value, (_key, item) => {
    if (typeof item !== 'bigint') return item;
    return rawJson ? rawJson(item.toString()) : item.toString();
  });
}
export const useWorkbenchStore = defineStore('workbench', () => {
  const endpoint = ref(defaultEndpoint());
  const connectionStatus = ref<ConnectionStatus>('offline');
  const stateReady = ref(false);
  const agentStateReady = ref(false);
  const connectionError = ref('');
  const registeredClient = ref<ClientInfo | null>(null);
  const agentUiBundle = ref<AgentUiBundle | null>(null);
  const agentUiError = ref('');
  const agentUiAddress = ref('');
  const agentUiLoading = ref(false);
  const agentUsage = ref<AgentUsageSnapshot | null>(null);
  const agentUsageError = ref('');
  const agentUsageQueries = new Map<string, { address: string; identity: string }>();
  const agentInstanceEpochs = new Map<string, number>();
  let knownAgentIdentities = new Map<string, string>();
  let requestedAgentUsageIdentity: string | null = null;
  const uiQueries = new Map<string, { address: string; identity: string | null; connection: number }>();
  const workspaceSnapshots = ref<WorkspaceSnapshot[]>([]);
  const activeAgentInfos = ref<AgentInfo[]>([]);
  const turnStates = ref(new Map<string, string | null>());
  const taskStates = ref(new Map<string, TaskSnapshot[]>());
  const toolDefinitions = ref(new Map<string, AgentTool[]>());
  const agentLogs = ref(new Map<string, AgentLogRecord[]>());
  const mclRecords = ref(new Map<string, AgentMclRecord[]>());
  const recordQueries = new Map<string, QueryContext>();
  const definitions = ref<WorkspaceConfig[]>([]);
  const runtimeWorkspaces = ref<WorkspaceInfo[]>([]);
  const agentStates = ref<AgentState[]>([]);
  const memoryViews = ref(new Map<string, MemoryView>());
  const blockSyncRevisions = new Map<string, bigint>();
  const driverNotifications = ref(new Map<string, DriverNotification[]>());
  const visibleDriverErrors = ref(new Map<string, DriverNotification[]>());
  const pendingDriverErrors = new Map<string, DriverNotification>();
  const previousDriverPhases = new Map<string, string | null>();
  const selectedWorkspaceKey = ref('');
  const selectedAgent = ref<string | null>(null);
  const expandedWorkspaceKeys = ref(new Set<string>());
  const workspaceOperationPending = ref(false);
  const workspaceNotice = ref('');
  const logs = ref<RuntimeLog[]>([]);
  const lastFailures = ref(new Map<string, { message: string }>());
  const logCursors = ref(new Map<string, number | null>());
  const agentLogHistoryLoaded = computed(() =>
    !selectedAgent.value || logCursors.value.get(selectedAgent.value) === null,
  );
  const modelConfigContent = ref<string | null>(null);
  const modelConfigError = ref('');
  const modelConfigLoading = ref(false);
  const modelConfigQueries = new Set<string>();
  const modelOptions = computed(() => parseModelRoutes(modelConfigContent.value));
  let messageClock = 0;
  function currentMessageTime(): number {
    messageClock = Math.max(Date.now(), messageClock + 1);
    return messageClock;
  }
  // AgentMessage has no standard wall clock. Never timestamp a historical row
  // with the time the window happened to be loaded. Prefer a successful audit
  // keyed by the host inference ID, falling back to live full receipt only.
  const replyTimes = ref(new Map<string, Map<string, number>>());
  // Older user pages have no timestamp or request ID. Associate a Driver's
  // append -> turn.start only with that turn's first recorded assistant.
  const userTimes = ref(new Map<string, Map<string, number>>());
  const auditWindows = new Map<string, { limit: number; before?: number | null }>();
  function rememberReplyTime(address: string, id: string, time: number, live = false) {
    if (!id || !messageTime(time)) return;
    if (!replyTimes.value.has(address)) replyTimes.value.set(address, new Map());
    const times = replyTimes.value.get(address)!;
    if (live && times.has(id)) return;
    times.set(id, time);
    if (times.size > MEMORY_MAX_WINDOW) times.delete(times.keys().next().value!);
  }
  const streams = ref(new Map<string, StreamEntry>());
  const abortGuards = ref(new Map<string, AbortGuard>());
  const pending = new Map<string, PendingCommand>();
  const completedStreams = new Set<string>();
  const abortedStreams = new Set<string>();
  // Tools are advertised by the Agent state and are read-only in this panel.
  const toolOptions = computed(() => selectedAgentState.value?.tools ?? []);
  const sandboxOptions = computed(() => ({
    options: selectedAgentState.value?.sandboxes ?? [],
    activated: selectedAgentState.value?.sandbox ? [selectedAgentState.value.sandbox] : [],
    resources:
      activeAgentInfos.value.find((info) => info.address === selectedAgent.value)?.sandboxes ?? [],
  }));
  let socket: WebSocket | null = null;
  let registrationId = '';
  const listQueries = new Map<string, 'workspace.req' | 'agent.req'>();
  let routeRevision = 0;
  let connectionEpoch = 0;
  let initializedSelection = false;
  let autoSelectSingle = true;
  let reconnectTimer: ReturnType<typeof setTimeout> | undefined;
  let reconnectAttempt = 0;
  let shouldReconnect = true;
  const workspaces = computed(() =>
    definitions.value.map((definition) => {
      const runtime = runtimeWorkspaces.value.find(
        (candidate) => candidate.definition_path === definition.path,
      );
      return {
        path: definition.path,
        id: runtime?.id ?? '',
        name: workspaceDisplayName(definition.cache, definition.path, runtime?.id ?? null),
        project_root: runtime?.project_root ?? definition.cache.project_root,
        agents: runtime?.agents ?? [],
      };
    }),
  );
  const selectedDefinition = computed(
    () =>
      definitions.value.find((definition) => definition.path === selectedWorkspaceKey.value) ??
      null,
  );
  const selectedWorkspace = computed(
    () =>
      workspaces.value.find((workspace) => workspace.path === selectedWorkspaceKey.value) ?? null,
  );
  const selectedRuntimeWorkspace = computed(
    () =>
      runtimeWorkspaces.value.find(
        (workspace) => workspace.definition_path === selectedWorkspaceKey.value,
      ) ?? null,
  );
  const selectedAgentState = computed(
    () =>
      agentStates.value.find(
        (state) =>
          state.agent === selectedAgent.value &&
          workspaceKey(state.workspace) === selectedRuntimeWorkspace.value?.id,
      ) ?? null,
  );
  const selectedAgentUsage = computed<AgentUsageSnapshot | null>(() => {
    const snapshot = agentUsage.value;
    const address = selectedAgent.value;
    if (!snapshot || !address || snapshot.address !== address) return null;
    return agentIdentity(address) === snapshot.identity ? snapshot : null;
  });
  const selectedAgentUsageError = computed(() => {
    const address = selectedAgent.value;
    if (!address || !agentUsageError.value) return '';
    return agentIdentity(address) === requestedAgentUsageIdentity ? agentUsageError.value : '';
  });
  const selectedAgentName = computed(() => {
    const address = selectedAgent.value;
    if (!address) return 'Choose an agent';
    const workspace = workspaceSnapshots.value.find(
      (candidate) => candidate.address === selectedRuntimeWorkspace.value?.id,
    );
    const registration = workspace?.agents.find((agent) => {
      if (agent.category === 'archived') return false;
      if (agent.node_name) return `${agent.parent_node}/${agent.node_name}` === address;
      return address.includes(agent.id) || agent.id.includes(resourceName(address));
    });
    return registration?.alias?.trim() || registration?.node_name || resourceName(address);
  });
  const selectedAgentReady = computed(() => selectedAgentState.value?.status === 'running');
  const selectedAgentIdle = computed(
    () => selectedAgentReady.value && !selectedAgentState.value?.turn,
  );
  const selectedAgentWorking = computed(
    () => selectedAgentReady.value && !!selectedAgentState.value?.turn,
  );
  const selectedDriverState = computed(() => selectedAgentState.value?.driver_state ?? null);
  const selectedDriverNotifications = computed<DriverNotification[]>(() => {
    const address = selectedAgent.value;
    return address ? (driverNotifications.value.get(address) ?? []) : [];
  });
  const selectedDriverErrors = computed<DriverErrorNotification[]>(() => {
    const address = selectedAgent.value;
    return address
      ? driverErrorNotifications(visibleDriverErrors.value.get(address) ?? [])
      : [];
  });
  const selectedMemoryView = computed(() => {
    const address = selectedAgent.value;
    const view = address ? memoryViews.value.get(address) : null;
    if (!view || !address || view.connection !== connectionEpoch) return null;
    return view.identity === agentIdentity(address) ? view : null;
  });
  const memoryHasOlder = computed(
    () =>
      !!selectedMemoryView.value &&
      selectedMemoryView.value.loaded &&
      selectedMemoryView.value.limit < MEMORY_MAX_WINDOW &&
      selectedMemoryView.value.messages.length >= selectedMemoryView.value.limit,
  );
  const selectedMemoryError = computed(() => selectedMemoryView.value?.error ?? '');
  const selectedCanContinue = computed(() => {
    if (connectionStatus.value !== 'online' || !stateReady.value || !agentStateReady.value)
      return false;
    const target = currentTarget(false);
    if (!target) return false;
    const view = selectedMemoryView.value;
    if (
      !view ||
      !view.loaded ||
      view.loading ||
      view.pending ||
      view.error ||
      view.workspace !== target.workspace ||
      view.identity !== agentIdentity(target.agent)
    )
      return false;
    if (!selectedAgentIdle.value) return false;
    const phase = driverPhase(selectedDriverState.value);
    if (
      phase === 'inference' ||
      phase === 'toolcall' ||
      phase === 'retry' ||
      phase === 'compact'
    )
      return false;
    const last = view.messages.at(-1);
    if (!last) return false;
    return !(last.type === 'assistant' && last.stop_reason === 'completed');
  });
  const selectedAbortGuard = computed(() =>
    [...abortGuards.value.values()].find(
      (guard) =>
        guard.workspace === selectedRuntimeWorkspace.value?.id &&
        guard.agent === selectedAgent.value,
    ),
  );
  const abortPending = computed(() => selectedAgentWorking.value && !!selectedAbortGuard.value);
  const canAbortTurn = computed(() => selectedAgentWorking.value && !abortPending.value);
  const sidebarTree = computed(() =>
    buildWorkspaceSidebar(
      workspaceSnapshots.value,
      agentStates.value,
      selectedWorkspaceKey.value,
      selectedAgent.value,
    ),
  );
  const selectedMemoryEntries = computed<ConversationEntry[]>(() => {
    const view = selectedMemoryView.value;
    const address = selectedAgent.value;
    if (!view || !address || view.workspace !== selectedRuntimeWorkspace.value?.id) return [];
    const times = replyTimes.value.get(address);
    const starts = userTimes.value.get(address);
    if (!times && !starts) return view.entries;
    return view.entries.map((entry, index) => {
      if (entry.timestamp) return entry;
      const next = view.entries[index + 1];
      const timestamp = entry.role === 'user' && next?.role === 'assistant'
        ? starts?.get(next.id)
        : entry.role === 'assistant' ? times?.get(entry.id) : undefined;
      return timestamp ? { ...entry, timestamp } : entry;
    });
  });
  const visibleMessages = computed(() => {
    const base = selectedMemoryEntries.value;
    const persistedRequestIds = new Set<string>();
    for (const entry of base) {
      const requestId = requestIdOfEntry(entry);
      if (requestId) persistedRequestIds.add(requestId);
    }
    const live = [...streams.value.values()]
      .filter(
        (entry) =>
          entry.workspaceKey === selectedRuntimeWorkspace.value?.id &&
          entry.agent === selectedAgent.value &&
          !(
            persistedRequestIds.has(entry.id) ||
            (requestIdOfEntry(entry) !== null && persistedRequestIds.has(requestIdOfEntry(entry)!))
          ),
      )
      .sort((left, right) => left.timestamp - right.timestamp);
    // Block messages keep their evaluated order; live generations trail until
    // a matching persisted assistant with the same request_id replaces them.
    return mergeToolResults([...base, ...live]);
  });
  const selectedMclEntries = computed(() => {
    const target = currentTarget(false);
    if (!target) return [];
    const workspace = selectedAgentState.value!.workspace;
    return (mclRecords.value.get(targetKey(target)) ?? []).map((record) => ({
      key: `${workspaceKey(workspace)}:${target.agent}:mcl:${record.sequence}`,
      id: '',
      workspaceKey: workspaceKey(workspace),
      agent: target.agent,
      role: 'record' as const,
      thinking: '',
      content: record.content,
      toolCalls: [],
      failed: false,
      timestamp: record.created_at_ms,
      kind: 'mcl',
      payload: record.payload,
      source: record.source,
      messageType: null,
      sequence: record.sequence,
      toolCallId: null,
      toolName: null,
    }));
  });
  const selectedSessionLogs = computed<RuntimeLog[]>(() => {
    const target = currentTarget(false);
    if (!target) return [];
    return (agentLogs.value.get(targetKey(target)) ?? []).map((r) => ({
      key: `${target.agent}:log:${r.sequence}`,
      timestamp: r.created_at_ms,
      level: r.level.toUpperCase(),
      target: r.source,
      message: r.message,
      fields: [{ name: 'stage', value: r.stage }],
    }));
  });
  const contextTokens = computed(() => latestContextTokens(visibleMessages.value));
  const contextWindowTokens = computed(
    () => selectedAgentState.value?.model?.context_window_tokens ?? null,
  );
  const tokenUsage = computed(() => {
    let input = 0,
      output = 0,
      cached = 0;
    for (const entry of visibleMessages.value) {
      if (entry.role !== 'assistant') continue;
      const value =
        isRecord(entry.payload) && isRecord(entry.payload.message)
          ? entry.payload.message
          : entry.payload;
      const usage = isRecord(value) && isRecord(value.usage) ? value.usage : null;
      if (!usage) continue;
      input += typeof usage.input_tokens === 'number' ? usage.input_tokens : 0;
      output += typeof usage.output_tokens === 'number' ? usage.output_tokens : 0;
      cached += typeof usage.cache_hit_tokens === 'number' ? usage.cache_hit_tokens : 0;
    }
    return { input, output, cached };
  });
  function addLog(
    level: string,
    message: string,
    target = 'ui',
    fields: RuntimeLog['fields'] = [],
  ) {
    logs.value.push({
      key: randomId(),
      timestamp: Date.now(),
      level,
      message,
      target,
      fields,
    });
    if (logs.value.length > MAX_LOGS) logs.value.splice(0, logs.value.length - MAX_LOGS);
  }
  function connected(): boolean {
    return socket?.readyState === WebSocket.OPEN && registeredClient.value !== null;
  }
  function controlText(value: string): boolean {
    return /\p{Cc}/u.test(value);
  }
  function sendQuery(type: 'workspace.req' | 'agent.req') {
    if (connected()) {
      const id = randomId();
      listQueries.set(id, type);
      socket!.send(serializeClientMessage({ type, id, message: {} } satisfies ClientMessage));
    }
  }
  function queryState() {
    sendQuery('workspace.req');
    sendQuery('agent.req');
    const target = currentTarget(false);
    if (target) queryAgentDetails(target);
  }
  function targetKey(target: Pick<Target, 'agent'>): string {
    return `${target.agent}`;
  }
  function matchesTarget(target: Pick<Target, 'agent'>): boolean {
    return agentStates.value.some((s) => s.agent === target.agent);
  }
  function identityKey(info: AgentInfo, epoch: number): string {
    return [
      info.address,
      info.workspace,
      info.creator.address,
      info.creator.task_id,
      String(epoch),
    ].join('\u001f');
  }
  function updateAgentInstanceEpochs(): string[] {
    const next = new Map<string, string>();
    const changed: string[] = [];
    for (const info of activeAgentInfos.value) {
      const previous = knownAgentIdentities.get(info.address);
      let epoch = agentInstanceEpochs.get(info.address) ?? 0;
      if (previous !== identityKey(info, epoch)) {
        agentInstanceEpochs.set(info.address, ++epoch);
        if (previous !== undefined) changed.push(info.address);
      }
      next.set(info.address, identityKey(info, epoch));
    }
    knownAgentIdentities = next;
    return changed;
  }
  function agentIdentity(address: string): string | null {
    return knownAgentIdentities.get(address) ?? null;
  }
  function resetAgentInstanceState(address: string) {
    const drop = <T>(source: Map<string, T>) =>
      new Map([...source].filter(([key]) => key !== address));
    turnStates.value = drop(turnStates.value);
    taskStates.value = drop(taskStates.value);
    agentLogs.value = drop(agentLogs.value);
    logCursors.value = drop(logCursors.value);
    mclRecords.value = drop(mclRecords.value);
    replyTimes.value.delete(address);
    userTimes.value.delete(address);
    auditWindows.delete(address);
    memoryViews.value = drop(memoryViews.value);
    driverNotifications.value = drop(driverNotifications.value);
    visibleDriverErrors.value = drop(visibleDriverErrors.value);
    pendingDriverErrors.delete(address);
    blockSyncRevisions.delete(address);
    previousDriverPhases.delete(address);
    streams.value = new Map([...streams.value].filter(([, stream]) => stream.agent !== address));
    for (const [id, guard] of abortGuards.value)
      if (guard.agent === address) abortGuards.value.delete(id);
    for (const [id, query] of recordQueries)
      if (query.agent === address) recordQueries.delete(id);
    for (const [id, query] of uiQueries)
      if (query.address === address) uiQueries.delete(id);
    if (agentUiAddress.value === address) {
      agentUiAddress.value = '';
      agentUiBundle.value = null;
      agentUiLoading.value = false;
      agentUiError.value = '';
    }
  }
  function clearAgentUsage() {
    agentUsage.value = null;
    agentUsageError.value = '';
    agentUsageQueries.clear();
    requestedAgentUsageIdentity = null;
  }
  function sendAgentUsageRequest(address: string, identity: string): boolean {
    if (!connected()) return false;
    const id = randomId();
    agentUsageQueries.set(id, { address, identity });
    try {
      socket!.send(
        serializeClientMessage({
          type: 'agent.usage.req',
          id,
          message: { address },
        } satisfies ClientMessage),
      );
    } catch {
      agentUsageQueries.delete(id);
      return false;
    }
    return true;
  }
  function reconcileAgentUsage() {
    const address = selectedAgent.value;
    const identity = address ? agentIdentity(address) : null;
    if (!address || !identity || !connected() || !agentStateReady.value) {
      clearAgentUsage();
      return;
    }
    if (requestedAgentUsageIdentity === identity) return;
    agentUsage.value = null;
    agentUsageError.value = '';
    agentUsageQueries.clear();
    requestedAgentUsageIdentity = identity;
    if (!sendAgentUsageRequest(address, identity)) requestedAgentUsageIdentity = null;
  }
  function applyAgentUsage(
    address: string,
    identity: string,
    revision: bigint,
    usage: AgentTokenUsage,
  ): boolean {
    const current = agentUsage.value;
    if (current && current.identity === identity && revision <= current.revision) return false;
    agentUsage.value = { address, identity, revision, usage };
    agentUsageError.value = '';
    return true;
  }
  function handleAgentUsageRes(event: Extract<ServerMessage, { type: 'agent.usage.res' }>) {
    const query = agentUsageQueries.get(event.id);
    if (!query) return;
    agentUsageQueries.delete(event.id);
    if (query.address !== event.address || selectedAgent.value !== event.address) return;
    const identity = agentIdentity(event.address);
    if (!identity || identity !== query.identity || identity !== requestedAgentUsageIdentity)
      return;
    if (!event.success) {
      agentUsageError.value = event.error.message;
      return;
    }
    agentUsageError.value = '';
    applyAgentUsage(event.address, identity, event.revision, event.usage);
  }
  function handleAgentUsageSync(event: Extract<ServerMessage, { type: 'agent.usage.sync' }>) {
    if (selectedAgent.value !== event.address) return;
    const identity = agentIdentity(event.address);
    if (!identity || identity !== requestedAgentUsageIdentity) return;
    applyAgentUsage(event.address, identity, event.revision, event.usage);
  }
  function queryContext(target: Target): QueryContext {
    return {
      ...target,
      identity: agentIdentity(target.agent),
      connection: connectionEpoch,
    };
  }
  function queryContextValid(query: QueryContext): boolean {
    return query.connection === connectionEpoch && query.identity === agentIdentity(query.agent);
  }
  function queryAgentDetails(target: Target) {
    if (!connected()) return;
    for (const type of ['agent.turn.req', 'agent.task.req'] as const) {
      const id = randomId();
      recordQueries.set(id, queryContext(target));
      socket!.send(
        serializeClientMessage({
          type,
          id,
          message: { address: target.agent },
        } satisfies ClientMessage),
      );
    }
  }
  function queryRecords(kind: 'log' | 'mcl', range: RangeQuery = {}) {
    const target = currentTarget(false);
    if (!target || !connected()) return;
    const id = randomId();
    recordQueries.set(id, queryContext(target));
    socket!.send(
      serializeClientMessage({
        type: kind === 'log' ? 'agent.log.req' : 'agent.mcl.req',
        id,
        message: { address: target.agent, limit: 50, ...range },
      } satisfies ClientMessage),
    );
  }
  // At most one bounded audit page per expanded conversation window. Do not
  // replay the entire audit trail or add records to the activity inspector.
  function queryReplyTimes(target: Target, view: MemoryView) {
    const previous = auditWindows.get(target.agent);
    if (previous && (previous.limit >= view.limit || previous.before == null)) return;
    const times = replyTimes.value.get(target.agent);
    const starts = userTimes.value.get(target.agent);
    const needsTime = view.messages.some((m, i) => {
      if (m.type !== 'assistant' || !m.request_id) return false;
      const previous = view.messages[i - 1];
      if (previous?.type === 'user' && !messageTime(previous.tag?.created_at_ms) &&
          !starts?.has(m.request_id)) return true;
      return m.stop_reason === 'completed' && m.content?.trim() &&
        !times?.has(m.request_id) && !messageTime(m.tag?.created_at_ms);
    });
    if (!needsTime) return;
    const id = randomId();
    auditWindows.set(target.agent, { limit: view.limit });
    recordQueries.set(id, { ...queryContext(target), timeWindow: view.limit });
    socket!.send(
      serializeClientMessage({
        type: 'agent.mcl.req',
        id,
        message: {
          address: target.agent,
          limit: MEMORY_PAGE_SIZE * 10,
          ...(previous?.before ? { before_sequence: previous.before } : {}),
        },
      }),
    );
  }
  function memoryExpression(limit: number): string {
    return `(history + compact + recent)[-${limit}:]`;
  }
  function refreshMemoryView(targetOverride?: Target, resetWindow = false): Promise<void> {
    const target = targetOverride ?? currentTarget(false);
    if (!target || !connected()) return Promise.resolve();
    const state = agentStates.value.find(
      (candidate) =>
        candidate.agent === target.agent && workspaceKey(candidate.workspace) === target.workspace,
    );
    if (!state || state.status !== 'running') return Promise.resolve();
    const identity = agentIdentity(target.agent);
    if (!identity) return Promise.resolve();
    const existing = memoryViews.value.get(target.agent);
    let view: MemoryView;
    if (
      !existing ||
      existing.connection !== connectionEpoch ||
      existing.identity !== identity ||
      existing.workspace !== target.workspace
    ) {
      view = {
        address: target.agent,
        workspace: target.workspace,
        identity,
        connection: connectionEpoch,
        messages: [],
        entries: [],
        limit: MEMORY_PAGE_SIZE,
        loading: false,
        pending: false,
        loaded: false,
        error: '',
        requestId: null,
      };
    } else {
      view = { ...existing };
      if (resetWindow) view.limit = MEMORY_PAGE_SIZE;
    }
    if (view.loading) {
      view.pending = true;
      memoryViews.value = new Map(memoryViews.value).set(target.agent, view);
      return Promise.resolve();
    }
    const requestId = randomId();
    const requestedRevision = blockSyncRevisions.get(target.agent) ?? null;
    view.loading = true;
    view.pending = false;
    view.requestId = requestId;
    view.error = '';
    memoryViews.value = new Map(memoryViews.value).set(target.agent, view);
    return request(
      {
        type: 'agent.evaluate',
        id: requestId,
        message: { address: target.agent, expression: memoryExpression(view.limit) },
      },
      target,
      true,
    )
      .then((data) => {
        if (!Array.isArray(data) || !data.every(isBasicAgentMessage))
          throw new Error('agent.evaluate did not return standard messages');
        const current = memoryViews.value.get(target.agent);
        if (
          !current ||
          current.requestId !== requestId ||
          current.connection !== connectionEpoch ||
          current.identity !== identity
        )
          return;
        const latestRevision = blockSyncRevisions.get(target.agent) ?? null;
        const next: MemoryView = {
          ...current,
          loading: false,
          requestId: null,
          loaded: true,
          error: '',
        };
        // The Driver archives and replaces several Blocks in separate writes.
        // Keep the previous view until the exit-phase refresh, not a partial mix.
        if (previousDriverPhases.get(target.agent) === 'compact') {
          next.pending = false;
          memoryViews.value = new Map(memoryViews.value).set(target.agent, next);
          return;
        }
        if (current.pending || latestRevision !== requestedRevision) {
          next.pending = false;
          memoryViews.value = new Map(memoryViews.value).set(target.agent, next);
          void refreshMemoryView(target);
          return;
        }
        next.messages = data as BasicAgentMessage[];
        next.entries = entriesFromMessages(current, next.messages);
        memoryViews.value = new Map(memoryViews.value).set(target.agent, next);
        reconcileStreams();
        // A failed optional timestamp lookup must not invalidate the transcript.
        if (connected()) queryReplyTimes(target, next);
      })
      .catch((error) => {
        const current = memoryViews.value.get(target.agent);
        if (!current || current.requestId !== requestId) return;
        memoryViews.value = new Map(memoryViews.value).set(target.agent, {
          ...current,
          loading: false,
          pending: false,
          requestId: null,
          loaded: true,
          error: error instanceof Error ? error.message : String(error),
        });
      });
  }
  function markMemoryDirty(address: string) {
    const view = memoryViews.value.get(address);
    if (view) {
      memoryViews.value = new Map(memoryViews.value).set(address, { ...view, pending: true });
    }
    const target = currentTarget(false);
    if (target?.agent === address && !view?.loading) void refreshMemoryView(target);
  }
  function refreshAgentView(): Promise<void> {
    return refreshMemoryView();
  }
  function loadOlderHistory() {
    const target = currentTarget(false);
    const view = target ? memoryViews.value.get(target.agent) : null;
    if (!target || !view || !memoryHasOlder.value) return;
    memoryViews.value = new Map(memoryViews.value).set(target.agent, {
      ...view,
      limit: Math.min(MEMORY_MAX_WINDOW, view.limit + MEMORY_PAGE_SIZE),
    });
    void refreshMemoryView(target);
  }
  function rejectPending(message: string) {
    for (const command of pending.values()) {
      clearTimeout(command.timeout);
      command.reject(new Error(message));
    }
    pending.clear();
  }
  function resourcesReset() {
  }
  function closeSocket() {
    connectionEpoch++;
    if (socket) {
      socket.onclose = null;
      socket.close();
      socket = null;
    }
    registeredClient.value = null;
    stateReady.value = false;
    agentStateReady.value = false;
    resourcesReset();
    replyTimes.value.clear();
    userTimes.value.clear();
    auditWindows.clear();
    recordQueries.clear();
    logCursors.value.clear();
    memoryViews.value = new Map();
    blockSyncRevisions.clear();
    driverNotifications.value = new Map();
    visibleDriverErrors.value = new Map();
    pendingDriverErrors.clear();
    previousDriverPhases.clear();
    listQueries.clear();
    uiQueries.clear();
    registrationId = '';
    modelConfigQueries.clear();
    modelConfigLoading.value = false;
    agentUiAddress.value = '';
    agentUiBundle.value = null;
    agentUiLoading.value = false;
    agentUiError.value = '';
    streams.value = new Map();
    completedStreams.clear();
    abortedStreams.clear();
    abortGuards.value.clear();
    clearAgentUsage();
    rejectPending('Backend WebSocket closed');
  }
  function connect(rawEndpoint?: string): boolean {
    if (rawEndpoint !== undefined) {
      try {
        endpoint.value = normalizeEndpoint(rawEndpoint);
      } catch (error) {
        const detail = error instanceof Error ? error.message : String(error);
        addLog('ERROR', detail, 'ui.connect');
        connectionError.value = 'Invalid WebSocket endpoint';
        return false;
      }
    }
    shouldReconnect = true;
    clearTimeout(reconnectTimer);
    closeSocket();
    connectionError.value = '';
    connectionStatus.value = 'connecting';
    const next = new WebSocket(endpoint.value);
    socket = next;
    next.onopen = () => {
      if (socket !== next) return;
      registrationId = randomId();
      next.send(
        serializeClientMessage({
          type: 'connection.register',
          id: registrationId,
          message: { client_type: 'webui', name: `webui-${randomId()}` },
        } satisfies ClientMessage),
      );
    };
    next.onmessage = (event) => {
      if (socket !== next || typeof event.data !== 'string') return;
      const parsed = parseServerMessage(event.data);
      if (parsed) handleServerMessage(parsed);
      else addLog('WARN', 'Ignored an invalid or unsupported backend message');
    };
    next.onerror = () => {
      if (socket === next) connectionError.value = 'Unable to reach the daemon';
    };
    next.onclose = () => {
      if (socket !== next) return;
      connectionEpoch++;
      socket = null;
      registeredClient.value = null;
      stateReady.value = false;
      agentStateReady.value = false;
      connectionStatus.value = 'offline';
      streams.value = new Map();
      completedStreams.clear();
      abortedStreams.clear();
      abortGuards.value.clear();
      replyTimes.value.clear();
      userTimes.value.clear();
      auditWindows.clear();
      recordQueries.clear();
      memoryViews.value = new Map();
      blockSyncRevisions.clear();
      driverNotifications.value = new Map();
      visibleDriverErrors.value = new Map();
      pendingDriverErrors.clear();
      previousDriverPhases.clear();
      listQueries.clear();
      uiQueries.clear();
      modelConfigQueries.clear();
      modelConfigLoading.value = false;
      agentUiAddress.value = '';
      agentUiBundle.value = null;
      agentUiLoading.value = false;
      agentUiError.value = '';
      resourcesReset();
      clearAgentUsage();
      rejectPending('Backend WebSocket disconnected');
      if (shouldReconnect)
        reconnectTimer = setTimeout(
          () => connect(),
          Math.min(1000 * 2 ** reconnectAttempt++, 10000),
        );
    };
    return true;
  }
  function disconnect() {
    shouldReconnect = false;
    clearTimeout(reconnectTimer);
    closeSocket();
    connectionStatus.value = 'offline';
  }
  function selectWorkspace(path: string) {
    initializedSelection = true;
    if (path === selectedWorkspaceKey.value) return;
    routeRevision++;
    autoSelectSingle = true;
    selectedWorkspaceKey.value = definitions.value.some((definition) => definition.path === path)
      ? path
      : '';
    const agents = selectedRuntimeWorkspace.value?.agents ?? [];
    selectedAgent.value = agents.length === 1 ? agents[0]! : null;
    if (selectedWorkspaceKey.value) expandWorkspace(selectedWorkspaceKey.value);
    if (selectedAgent.value) {
      const target = { workspace: selectedRuntimeWorkspace.value?.id ?? '', agent: selectedAgent.value };
      if (target.workspace) {
        queryAgentDetails(target);
        void refreshMemoryView(target, true);
      }
    }
    reconcileAgentUsage();
  }
  function selectAgent(agent: string | null, path = selectedWorkspaceKey.value) {
    if (path !== selectedWorkspaceKey.value) selectWorkspace(path);
    const accepted = agent && selectedRuntimeWorkspace.value?.agents.includes(agent) ? agent : null;
    if (accepted !== selectedAgent.value) routeRevision++;
    selectedAgent.value = accepted;
    autoSelectSingle = accepted !== null;
    if (accepted) {
      const target = { workspace: selectedRuntimeWorkspace.value?.id ?? '', agent: accepted };
      if (target.workspace) {
        queryAgentDetails(target);
        void refreshMemoryView(target, true);
      }
    }
    requestAgentUi(accepted);
    reconcileAgentUsage();
  }
  function agentUiFailure(error: ProtocolError): string {
    if (error.code === 'AgentUiNotReady') return 'Driver UI is not ready yet.';
    return `Driver UI unavailable: ${error.message}`;
  }
  function requestAgentUi(address: string | null = selectedAgent.value): void {
    if (!address || !connected()) return;
    const state = agentStates.value.find((candidate) => candidate.agent === address);
    if (!state || state.status !== 'running') return;
    const workspace = runtimeWorkspaces.value.find(
      (candidate) => candidate.id === workspaceKey(state.workspace),
    );
    if (!workspace || workspace.status !== 'running') return;
    const changed = agentUiAddress.value !== address;
    agentUiAddress.value = address;
    agentUiLoading.value = true;
    if (changed) {
      agentUiBundle.value = null;
      agentUiError.value = '';
    }
    const id = randomId();
    uiQueries.set(id, {
      address,
      identity: agentIdentity(address),
      connection: connectionEpoch,
    });
    socket!.send(
      serializeClientMessage({
        type: 'agent.ui.req',
        id,
        message: { address },
      } satisfies ClientMessage),
    );
  }
  function refreshAgentUi(): void {
    if (!agentUiAddress.value) return;
    const address = agentUiAddress.value;
    agentUiError.value = '';
    requestAgentUi(address);
  }
  function expandWorkspace(path: string) {
    expandedWorkspaceKeys.value = new Set(expandedWorkspaceKeys.value).add(path);
  }
  function toggleWorkspace(path: string) {
    const expanded = expandedWorkspaceKeys.value.has(path);
    if (path !== selectedWorkspaceKey.value) selectWorkspace(path);
    const next = new Set(expandedWorkspaceKeys.value);
    if (expanded) next.delete(path);
    else next.add(path);
    expandedWorkspaceKeys.value = next;
  }
  function reconcileSelection() {
    const paths = new Set(definitions.value.map((definition) => definition.path));
    expandedWorkspaceKeys.value = new Set(
      [...expandedWorkspaceKeys.value].filter((path) => paths.has(path)),
    );
    if (!initializedSelection && definitions.value.length)
      selectWorkspace(definitions.value[0]!.path);
    else if (selectedWorkspaceKey.value && !paths.has(selectedWorkspaceKey.value))
      selectWorkspace('');
    const members = selectedRuntimeWorkspace.value?.agents ?? [];
    if (selectedAgent.value && !members.includes(selectedAgent.value)) {
      routeRevision++;
      selectedAgent.value = null;
    }
    if (autoSelectSingle && !selectedAgent.value && members.length === 1) {
      routeRevision++;
      selectedAgent.value = members[0]!;
      const target = { workspace: selectedRuntimeWorkspace.value?.id ?? '', agent: members[0]! };
      if (target.workspace) {
        queryAgentDetails(target);
        void refreshMemoryView(target, true);
      }
    }
  }
  function currentTarget(required = true): Target | null {
    const workspace = selectedRuntimeWorkspace.value;
    const state = selectedAgentState.value;
    if (
      !workspace ||
      workspace.status !== 'running' ||
      !agentStateReady.value ||
      !selectedAgent.value ||
      !state ||
      !selectedAgentReady.value
    ) {
      if (required) throw new Error('Select a running agent explicitly');
      return null;
    }
    return { workspace: workspace.id, agent: selectedAgent.value };
  }
  function protocolFailure(error: ProtocolError): Error {
    const failure = new Error(error.message) as Error & { code?: string; details?: unknown };
    failure.name = 'ProtocolRequestError';
    failure.code = error.code;
    failure.details = error.details;
    return failure;
  }
  function commandContextValid(command: PendingCommand): boolean {
    if (command.connection !== connectionEpoch) return false;
    if (!command.target) return true;
    if (!matchesTarget(command.target)) return false;
    if (command.identity !== undefined && agentIdentity(command.target.agent) !== command.identity)
      return false;
    if (command.routeRevision !== undefined && command.routeRevision !== routeRevision) return false;
    return true;
  }
  function request(request: ClientMessage, target?: Target, read = false): Promise<unknown> {
    if (!connected()) return Promise.reject(new Error('Register a daemon connection first'));
    const identity = target ? agentIdentity(target.agent) : undefined;
    return new Promise((resolve, reject) => {
      const timeout = setTimeout(() => {
        pending.delete(request.id);
        reject(new Error('Request timed out; the backend operation may still be running'));
      }, 120000);
      pending.set(request.id, {
        resolve,
        reject,
        timeout,
        target,
        identity,
        connection: connectionEpoch,
        routeRevision: target ? routeRevision : undefined,
        read,
        turn:
          request.type === 'agent.turn.abort' || request.type === 'agent.turn.finish'
            ? request.message.turn
            : undefined,
        expectedType: COMMAND_RESULT[request.type],
      });
      try {
        socket!.send(serializeClientMessage(request));
      } catch (error) {
        clearTimeout(timeout);
        pending.delete(request.id);
        reject(error instanceof Error ? error : new Error(String(error)));
      }
    });
  }
  function captureAgentTarget(): () => void {
    if (!connected()) throw new Error('Register a daemon connection first');
    const captured = queryContext(currentTarget()!);
    const route = routeRevision;
    return () => {
      const current = currentTarget(false);
      if (!connected() || route !== routeRevision || !queryContextValid(captured) ||
          current?.workspace !== captured.workspace || current.agent !== captured.agent)
        throw new Error('Selected agent changed or is no longer running');
    };
  }
  function resourceTargetSnapshot(target: Target | null): string {
    if (!target || !connected()) return '';
    return JSON.stringify([
      endpoint.value,
      routeRevision,
      connectionEpoch,
      agentIdentity(target.agent),
      target.workspace,
      target.agent,
      selectedAgentState.value?.tools,
      selectedAgentState.value?.sandboxes,
    ]);
  }
  function assertTarget(target: Target, snapshot: string) {
    if (resourceTargetSnapshot(currentTarget(false)) !== snapshot)
      throw new Error('Selected agent changed during resource settings update');
  }
  function requireTrue(value: unknown, operation: string): true {
    if (value !== true)
      throw new Error(`${operation} did not return true; inspect state before retrying`);
    return true;
  }
  function requireConfigObject(value: unknown, operation: string): Record<string, unknown> {
    if (!isRecord(value)) throw new Error(`${operation} did not return a configuration object`);
    return value;
  }
  function requireMessageArray(value: unknown, operation: string): BasicAgentMessage[] {
    if (!Array.isArray(value) || !value.every(isBasicAgentMessage))
      throw new Error(`${operation} did not return message records`);
    return value;
  }
  function validBlockName(block: string): boolean {
    return /^[A-Za-z_][A-Za-z0-9_-]*$/u.test(block);
  }
  function validMessages(messages: RequestAgentMessage[]): RequestAgentMessage[] {
    if (!Array.isArray(messages) || !messages.every(isRequestAgentMessage))
      throw new Error('Messages must be standard submittable Agent messages without sequence');
    return messages;
  }
  function agentOperationTarget(override?: Target): Target {
    return override ?? currentTarget()!;
  }
  async function evaluateAgent(expression: string): Promise<BasicAgentMessage[]> {
    if (!expression.trim() || expression.includes('\u0000') || new TextEncoder().encode(expression).length > 16384)
      throw new Error('Enter a valid message expression up to 16 KiB');
    const target = agentOperationTarget();
    return requireMessageArray(
      await request(
        { type: 'agent.evaluate', id: randomId(), message: { address: target.agent, expression } },
        target,
      ),
      'agent.evaluate',
    );
  }
  async function setAgentWrapper(alias: string | null): Promise<true> {
    if (alias !== null && (typeof alias !== 'string' || !alias.trim()))
      throw new Error('Wrapper alias must be a non-empty string or explicit null');
    const target = agentOperationTarget();
    return requireTrue(
      await request({ type: 'agent.wrapper.set', id: randomId(), message: { address: target.agent, alias } }, target),
      'agent.wrapper.set',
    );
  }
  async function readAgentConfig(): Promise<AgentConfigDocument> {
    const target = agentOperationTarget();
    const data = await request({ type: 'agent.config.read', id: randomId(), message: { address: target.agent } }, target);
    if (!isAgentConfigDocument(data)) throw new Error('Invalid agent.config.read document');
    return data;
  }
  async function updateAgentConfig(content: string, revision: string): Promise<true> {
    if (typeof content !== 'string') throw new Error('Configuration content must be a string');
    if (new TextEncoder().encode(content).length > 1048576)
      throw new Error('Configuration exceeds the 1 MiB UTF-8 limit');
    if (!isAgentConfigDocument({ content, revision })) throw new Error('Invalid configuration content or revision');
    const target = agentOperationTarget();
    return requireTrue(
      await request({
        type: 'agent.config.update',
        id: randomId(),
        message: { address: target.agent, content, revision },
      }, target),
      'agent.config.update',
    );
  }
  async function getAgentConfig(targetOverride?: Target): Promise<Record<string, unknown>> {
    const target = agentOperationTarget(targetOverride);
    return requireConfigObject(
      await request({ type: 'agent.config.get', id: randomId(), message: { address: target.agent } }, target),
      'agent.config.get',
    );
  }
  async function setAgentConfig(path: string, value: unknown, targetOverride?: Target): Promise<true> {
    if (!path.trim() || controlText(path) || new TextEncoder().encode(path).length > 4096)
      throw new Error('Configuration path must be a non-empty key path');
    if (value === undefined) throw new Error('Configuration value is required');
    const target = agentOperationTarget(targetOverride);
    return requireTrue(
      await request(
        {
          type: 'agent.config.set',
          id: randomId(),
          message: { address: target.agent, path, value },
        },
        target,
      ),
      'agent.config.set',
    );
  }
  async function deleteAgentConfig(path: string): Promise<true> {
    if (!path.trim() || controlText(path) || new TextEncoder().encode(path).length > 4096)
      throw new Error('Configuration path must be a non-empty key path');
    const target = agentOperationTarget();
    return requireTrue(
      await request(
        { type: 'agent.config.delete', id: randomId(), message: { address: target.agent, path } },
        target,
      ),
      'agent.config.delete',
    );
  }
  async function setAgentModel(parameters: Record<string, unknown>, targetOverride?: Target): Promise<true> {
    if (!isRecord(parameters)) throw new Error('Model parameters must be an object');
    const target = agentOperationTarget(targetOverride);
    return requireTrue(
      await request(
        {
          type: 'agent.model.set',
          id: randomId(),
          message: { address: target.agent, parameters },
        },
        target,
      ),
      'agent.model.set',
    );
  }
  async function createAgentBlock(block: string): Promise<true> {
    if (!validBlockName(block)) throw new Error('Block name is invalid');
    const target = agentOperationTarget();
    return requireTrue(
      await request(
        {
          type: 'agent.block.create',
          id: randomId(),
          message: { address: target.agent, block },
        },
        target,
      ),
      'agent.block.create',
    );
  }
  async function readAgentBlock(block: string): Promise<AgentBlockDocument> {
    if (!validBlockName(block)) throw new Error('Block name is invalid');
    const target = agentOperationTarget();
    const data = await request({ type: 'agent.block.read', id: randomId(), message: { address: target.agent, block } }, target);
    if (!isAgentBlockDocument(data)) throw new Error('Invalid block document');
    return data;
  }
  async function editAgentBlockMessage(
    block: string, index: number, revision: string, replacement: RequestAgentMessage | null,
  ): Promise<true> {
    if (!validBlockName(block)) throw new Error('Block name is invalid');
    if (!Number.isSafeInteger(index) || index < 0) throw new Error('Invalid message index');
    if (!/^[0-9a-f]{64}$/.test(revision)) throw new Error('Invalid block revision');
    const messages: [] | [RequestAgentMessage] = replacement === null ? [] : [replacement];
    validMessages(messages);
    const target = agentOperationTarget();
    return requireTrue(await request({
      type: 'agent.block.edit', id: randomId(),
      message: { address: target.agent, block, index, revision, messages },
    }, target), 'agent.block.edit');
  }
  async function setAgentBlock(block: string, messages: RequestAgentMessage[]): Promise<true> {
    if (!validBlockName(block)) throw new Error('Block name is invalid');
    validMessages(messages);
    const target = agentOperationTarget();
    return requireTrue(
      await request(
        {
          type: 'agent.block.set',
          id: randomId(),
          message: { address: target.agent, block, messages },
        },
        target,
      ),
      'agent.block.set',
    );
  }
  async function appendAgentBlock(block: string, messages: RequestAgentMessage[]): Promise<true> {
    if (!validBlockName(block)) throw new Error('Block name is invalid');
    validMessages(messages);
    const target = agentOperationTarget();
    return requireTrue(
      await request(
        {
          type: 'agent.block.append',
          id: randomId(),
          message: { address: target.agent, block, messages },
        },
        target,
      ),
      'agent.block.append',
    );
  }
  async function snapshotAgentBlock(name?: string): Promise<true> {
    if (name !== undefined) {
      if (
        typeof name !== 'string' ||
        name.length === 0 ||
        new TextEncoder().encode(name).length > 200 ||
        !/^[A-Za-z0-9_.-]+$/u.test(name) ||
        name.startsWith('.') ||
        name.endsWith('.')
      )
        throw new Error('Snapshot name must be 1-200 unique name characters');
    }
    const target = agentOperationTarget();
    return requireTrue(
      await request(
        {
          type: 'agent.block.snapshot',
          id: randomId(),
          message: { address: target.agent, ...(name === undefined ? {} : { name }) },
        },
        target,
      ),
      'agent.block.snapshot',
    );
  }
  async function listAgentBlockSnapshots(): Promise<BlockSnapshotsData> {
    const target = agentOperationTarget();
    const data = await request(
      {
        type: 'agent.block.snapshots',
        id: randomId(),
        message: { address: target.agent },
      },
      target,
    );
    if (
      !isRecord(data) ||
      !isRecord(data.timeline) ||
      !Array.isArray(data.snapshots) ||
      !data.snapshots.every(isRecord)
    )
      throw new Error('agent.block.snapshots did not return a snapshot listing');
    return { timeline: data.timeline, snapshots: data.snapshots };
  }
  async function restoreAgentBlock(id: number | bigint): Promise<true> {
    const snapshotId = typeof id === 'bigint' ? id : BigInt(id);
    if (snapshotId <= 0n || snapshotId > 18446744073709551615n)
      throw new Error('Snapshot id is outside the positive u64 range');
    const target = agentOperationTarget();
    return requireTrue(
      await request(
        {
          type: 'agent.block.restore',
          id: randomId(),
          message: { address: target.agent, id: snapshotId },
        },
        target,
      ),
      'agent.block.restore',
    );
  }
  async function startAgentTurn(): Promise<string> {
    const target = agentOperationTarget();
    const value = await request(
      { type: 'agent.turn.start', id: randomId(), message: { address: target.agent } },
      target,
    );
    if (typeof value !== 'string' || !value.trim())
      throw new Error('agent.turn.start did not return a turn identifier');
    return value;
  }
  async function finishAgentTurn(turn: string): Promise<true> {
    if (!turn.trim() || controlText(turn) || new TextEncoder().encode(turn).length > 512)
      throw new Error('Turn identifier is required');
    const target = agentOperationTarget();
    return requireTrue(
      await request(
        {
          type: 'agent.turn.finish',
          id: randomId(),
          message: { address: target.agent, turn },
        },
        target,
      ),
      'agent.turn.finish',
    );
  }
  async function sendAgentDriver(value: unknown): Promise<true> {
    if (value === undefined) throw new Error('Driver send value is required');
    const target = agentOperationTarget();
    return requireTrue(
      await request(
        { type: 'agent.driver.send', id: randomId(), message: { address: target.agent, value } },
        target,
      ),
      'agent.driver.send',
    );
  }
  async function importAgentTool(alias: string, locator: string): Promise<true> {
    if (!validBlockName(alias)) throw new Error('Tool alias is invalid');
    if (
      !/^tool:(?!\.{1,2}\/)[^/\\:\p{Cc}]+\/(?!\.{1,2}:)[^/\\:\p{Cc}]+:(?!\.{1,2}$)[^/\\:\p{Cc}]+$/u.test(
        locator,
      )
    )
      throw new Error('Tool locator must use tool:scope/name:tag');
    const target = agentOperationTarget();
    return requireTrue(
      await request(
        {
          type: 'agent.tool.import',
          id: randomId(),
          message: { address: target.agent, alias, locator },
        },
        target,
      ),
      'agent.tool.import',
    );
  }
  async function callAgentTools(
    messages: RequestAgentMessage[],
    turn?: string,
    targetOverride?: Target,
  ): Promise<BasicAgentMessage[]> {
    validMessages(messages);
    if (messages.length !== 1 || messages[0]!.type !== 'assistant')
      throw new Error('Tool calls require exactly one assistant message');
    if (
      turn !== undefined &&
      (typeof turn !== 'string' ||
        !turn.trim() ||
        controlText(turn) ||
        new TextEncoder().encode(turn).length > 512)
    )
      throw new Error('Explicit turn must be a valid non-empty turn identifier');
    const target = agentOperationTarget(targetOverride);
    return requireMessageArray(
      await request(
        {
          type: 'agent.tool.call',
          id: randomId(),
          message: {
            address: target.agent,
            messages,
            ...(turn === undefined ? {} : { turn }),
          },
        },
        target,
      ),
      'agent.tool.call',
    );
  }
  function requestModelConfig(): void {
    if (!connected()) return;
    const id = randomId();
    modelConfigQueries.add(id);
    modelConfigLoading.value = true;
    socket!.send(
      serializeClientMessage({
        type: 'model.config.req',
        id,
        message: {},
      } satisfies ClientMessage),
    );
  }
  async function updateModelConfig(content: string): Promise<unknown> {
    if (new TextEncoder().encode(content).length > 1048576)
      throw new Error('Model configuration exceeds the 1 MiB UTF-8 limit');
    return request({
      type: 'model.config.update',
      id: randomId(),
      message: { content },
    });
  }
  async function selectModel(id: string): Promise<void> {
    const target = currentTarget(false);
    if (!target) throw new Error('Select a running agent explicitly');
    const snapshot = resourceTargetSnapshot(target);
    let saved = false;
    try {
      const persist = await setAgentConfig('inference.model', id, target);
      requireTrue(persist, 'agent.config.set inference.model');
      saved = true;
      assertTarget(target, snapshot);
      const config = await getAgentConfig(target);
      assertTarget(target, snapshot);
      const inference = isRecord(config.inference) ? config.inference : null;
      if (!inference || inference.model !== id)
        throw new Error('Inference settings are unavailable for the selected model id');
      const applied = await setAgentModel(inference, target);
      requireTrue(applied, 'agent.model.set');
      assertTarget(target, snapshot);
      queryState();
    } catch (error) {
      const detail = error instanceof Error ? error.message : String(error);
      const message = saved
        ? `Model route saved but activation failed: ${detail}`
        : `Model route selection failed: ${detail}`;
      addLog('ERROR', message, 'ui.model');
      throw new Error(message);
    }
  }
  async function compactContext(): Promise<true> {
    const target = currentTarget(false);
    if (!target) throw new Error('Select a running agent explicitly');
    const result = await request(
      {
        type: 'agent.driver.send',
        id: randomId(),
        message: { address: target.agent, value: { type: 'compact' } },
      },
      target,
    );
    const confirmed = requireTrue(result, 'agent.driver.send');
    addLog('INFO', 'Compaction request enqueued', 'ui.compact');
    return confirmed;
  }
  const pendingContinueAgents = new Set<string>();
  async function continueAgent(): Promise<true> {
    if (!selectedCanContinue.value) throw new Error('Continue is not available');
    const target = currentTarget(false);
    if (!target) throw new Error('Select a running agent explicitly');
    if (pendingContinueAgents.has(target.agent))
      throw new Error('Continue request is already in flight');
    pendingContinueAgents.add(target.agent);
    try {
      const result = await request(
        {
          type: 'agent.driver.send',
          id: randomId(),
          message: { address: target.agent, value: { type: 'continue' } },
        },
        target,
      );
      const confirmed = requireTrue(result, 'agent.driver.send');
      addLog('INFO', 'Continue request enqueued', 'ui.continue');
      return confirmed;
    } finally {
      pendingContinueAgents.delete(target.agent);
    }
  }
  async function sendMessage(content: string, images: UserImage[] = []): Promise<true> {
    if (!content.trim() && !images.length) throw new Error('Message is empty');
    const target = currentTarget()!;
    if (!selectedAgentState.value?.model)
      throw new Error('Select an active model before sending messages');
    const message: RequestAgentMessage = {
      type: 'user',
      content: content.trim(),
      tag: { created_at_ms: Date.now() },
      data: images.map(({ media_type, data }) => ({ media_type, data })),
    };
    const result = await request(
      {
        type: 'agent.message.send',
        id: randomId(),
        message: { address: target.agent, messages: [message] },
      },
      target,
    );
    return requireTrue(result, 'agent.message.send');
  }
  function remember(set: Set<string>, key: string) {
    set.add(key);
    if (set.size > 1000) set.delete(set.values().next().value!);
  }
  function abortTurn(): Promise<unknown> {
    const target = currentTarget(false);
    const state = selectedAgentState.value;
    if (!target || !state?.turn || !canAbortTurn.value)
      return Promise.reject(new Error('No abortable turn is active'));
    if (!connected()) return Promise.reject(new Error('Register a daemon connection first'));
    const id = randomId();
    const guard: AbortGuard = {
      ...target,
      id,
      identity: agentIdentity(target.agent),
      turn: state.turn,
      failed: false,
      streamKeys: new Set(),
    };
    for (const [key, stream] of streams.value)
      if (
        stream.workspaceKey === target.workspace &&
        stream.agent === target.agent &&
        !stream.completed
      ) {
        guard.streamKeys.add(key);
        remember(abortedStreams, key);
        streams.value.set(key, { ...stream, frozen: true });
      }
    abortGuards.value.set(id, guard);
    return request(
      {
        type: 'agent.turn.abort',
        id,
        message: {
          address: target.agent,

          turn: state.turn,
        },
      },
      target,
    ).catch((error) => {
      const current = abortGuards.value.get(id);
      if (current) current.failed = true;
      addLog('ERROR', error instanceof Error ? error.message : String(error), 'ui.abort');
      queryState();
      throw error;
    });
  }
  function reconcileAbortGuards() {
    for (const [id, guard] of abortGuards.value) {
      if (guard.identity !== agentIdentity(guard.agent)) {
        abortGuards.value.delete(id);
        continue;
      }
      const state = agentStates.value.find(
        (candidate) =>
          workspaceKey(candidate.workspace) === guard.workspace && candidate.agent === guard.agent,
      );
      const sameTurn = state?.turn === guard.turn;
      if (guard.failed && sameTurn) {
        for (const key of guard.streamKeys) {
          abortedStreams.delete(key);
          const stream = streams.value.get(key);
          if (stream) streams.value.set(key, { ...stream, frozen: false });
        }
        abortGuards.value.delete(id);
      } else if (!state || state.turn !== guard.turn) abortGuards.value.delete(id);
    }
  }
  function discardIncompleteStreams(address: string) {
    let changed = false;
    const next = new Map(streams.value);
    for (const [key, stream] of next) {
      if (stream.agent !== address || stream.completed) continue;
      // A failed generation never receives full; ignore any late chunk and
      // remove its temporary row so it cannot look like it is still thinking.
      remember(completedStreams, key);
      next.delete(key);
      changed = true;
    }
    if (changed) streams.value = next;
  }
  function handleChunk(event: Extract<ServerMessage, { type: 'agent.message.chunk.sync' }>) {
    const state = agentStates.value.find((candidate) => candidate.agent === event.address);
    if (!state) return;
    const key = `${event.address}:${event.generation}`;
    if (event.tag && 'compact' in event.tag) return;
    if (completedStreams.has(key) || abortedStreams.has(key)) return;
    const guard = [...abortGuards.value.values()].find(
      (candidate) =>
        candidate.workspace === workspaceKey(state.workspace) && candidate.agent === event.address,
    );
    if (guard) {
      guard.streamKeys.add(key);
      remember(abortedStreams, key);
      return;
    }
    const old = streams.value.get(key);
    if (old && (old.frozen || old.completed || event.sequence <= old.lastSequence)) return;
    const message: StreamEntry = old
      ? { ...old }
      : {
          key,
          id: event.generation,
          workspaceKey: workspaceKey(state.workspace),
          agent: event.address,
          role: 'assistant',
          thinking: '',
          content: '',
          toolCalls: [],
          failed: false,
          timestamp: currentMessageTime(),
          kind: 'stream',
          payload: null,
          source: null,
          messageType: null,
          sequence: null,
          toolCallId: null,
          toolName: null,

          lastSequence: -1n,
          completed: false,
          frozen: false,
          tag: normalizeTag(event.tag),
        };
    // Chunk snapshots carry the complete text so far; replace, never append.
    message.thinking = event.reasoning;
    message.content = event.content;
    message.tag = normalizeTag(event.tag);
    message.lastSequence = event.sequence;
    streams.value = new Map(streams.value).set(key, message);
  }
  function settle(id: string, result: unknown, failure?: string | Error) {
    const command = pending.get(id);
    if (!command) return;
    clearTimeout(command.timeout);
    pending.delete(id);
    if (failure) command.reject(typeof failure === 'string' ? new Error(failure) : failure);
    else command.resolve(result);
  }
  function reconcileStreams() {
    if (!streams.value.size) return;
    const next = new Map<string, StreamEntry>();
    for (const [key, stream] of streams.value) {
      const live = agentStates.value.some(
        (state) =>
          state.agent === stream.agent && workspaceKey(state.workspace) === stream.workspaceKey,
      );
      if (!live) continue;
      const view = memoryViews.value.get(stream.agent);
      if (view && view.workspace === stream.workspaceKey && view.identity === agentIdentity(stream.agent)) {
        const persisted = new Set<string>();
        for (const message of view.messages) {
          const requestId = requestIdOfMessage(message);
          if (requestId) persisted.add(requestId);
        }
        const streamRequestId = requestIdOfEntry(stream);
        if (persisted.has(stream.id) || (streamRequestId !== null && persisted.has(streamRequestId)))
          continue;
      }
      next.set(key, stream);
    }
    if (next.size !== streams.value.size) streams.value = next;
  }
  // The Agent list is the authoritative activation set: release state that
  // belongs to instances that no longer exist.
  function pruneAgentState() {
    const live = new Set(activeAgentInfos.value.map((agent) => agent.address));
    const retain = <T>(source: Map<string, T>) =>
      new Map([...source].filter(([agent]) => live.has(agent)));
    turnStates.value = retain(turnStates.value);
    taskStates.value = retain(taskStates.value);
    agentLogs.value = retain(agentLogs.value);
    logCursors.value = retain(logCursors.value);
    mclRecords.value = retain(mclRecords.value);
    replyTimes.value = retain(replyTimes.value);
    userTimes.value = retain(userTimes.value);
    for (const address of auditWindows.keys()) if (!live.has(address)) auditWindows.delete(address);
    memoryViews.value = retain(memoryViews.value);
    driverNotifications.value = retain(driverNotifications.value);
    visibleDriverErrors.value = retain(visibleDriverErrors.value);
    for (const address of pendingDriverErrors.keys())
      if (!live.has(address)) pendingDriverErrors.delete(address);
    for (const address of blockSyncRevisions.keys())
      if (!live.has(address)) blockSyncRevisions.delete(address);
    for (const address of previousDriverPhases.keys())
      if (!live.has(address)) previousDriverPhases.delete(address);
  }
  function projectSnapshots() {
    const changedInstances = updateAgentInstanceEpochs();
    for (const address of changedInstances) resetAgentInstanceState(address);
    definitions.value = workspaceSnapshots.value.map((workspace) => ({
      path: workspace.address,
      cache: {
        name: workspace.alias,
        project_root: workspace.project_root,
        agents: workspace.agents
          .filter((agent) => agent.category === 'normal' && agent.node_name)
          .map((agent) => ({
            name: agent.node_name!,
            driver: agent.tool_path,
            home_root: '',
          })),
      },
    }));
    runtimeWorkspaces.value = workspaceSnapshots.value.map((workspace) => ({
      id: workspace.address,
      name: workspace.alias?.trim() || workspace.address.split('/').pop() || workspace.address,
      project_root: workspace.project_root,
      definition_path: workspace.address,
      status: workspace.status,
      error: null,
      agents: activeAgentInfos.value
        .filter((agent) => agent.workspace === workspace.address)
        .map((agent) => agent.address),
    }));
    agentStates.value = activeAgentInfos.value.map((a) => ({
      workspace: runtimeWorkspaces.value.find((w) => w.id === a.workspace) ?? {
        id: a.workspace,
        name: resourceName(a.workspace),
        project_root: '',
      },
      agent: a.address,
      creator: a.creator,
      status: a.status,
      turn: turnStates.value.get(`${a.address}`) ?? null,
      tools: a.tools.map((t) => t.alias),
      sandbox: a.sandbox,
      sandboxes: a.sandboxes.map((sandbox) => sandbox.alias),
      model: a.model,
      error: a.error,
      driver_state: a.driver_state,
    }));
    toolDefinitions.value = new Map(activeAgentInfos.value.map((a) => [`${a.address}`, a.tools]));
    for (const state of agentStates.value) {
      const key = `${workspaceKey(state.workspace)}:${state.agent}`;
      if (state.error) {
        const previous = lastFailures.value.get(key);
        lastFailures.value.set(key, { message: state.error.message });
        if (previous?.message !== state.error.message)
          addLog('ERROR', `${state.error.code}: ${state.error.message}`, 'ui.agent');
      } else if (['starting', 'running'].includes(state.status))
        lastFailures.value.delete(key);
    }
    reconcileAbortGuards();
    reconcileSelection();
    reconcileStreams();
    // Re-check the view once a compaction phase ends; the writes arrive as
    // several block.sync notifications and the final state is authoritative.
    for (const info of activeAgentInfos.value) {
      const phase = driverPhase(info.driver_state);
      const hadPrevious = previousDriverPhases.has(info.address);
      const previous = previousDriverPhases.get(info.address) ?? null;
      if (!hadPrevious || previous !== phase) {
        previousDriverPhases.set(info.address, phase);
        if (hadPrevious && previous === 'compact' && phase !== 'compact') {
          const target = currentTarget(false);
          if (target?.agent === info.address) void refreshMemoryView(target);
        }
        if (
          hadPrevious &&
          previous !== phase &&
          (phase === 'failed' || phase === 'retry' || phase === 'idle')
        )
          discardIncompleteStreams(info.address);
        if (phase === 'failed') {
          const pendingError = pendingDriverErrors.get(info.address);
          if (pendingError) {
            pendingDriverErrors.delete(info.address);
            const visible = visibleDriverErrors.value.get(info.address) ?? [];
            if (!visible.some((item) => item.id === pendingError.id))
              visibleDriverErrors.value = new Map(visibleDriverErrors.value).set(info.address, [
                ...visible,
                pendingError,
              ].slice(-MAX_NOTIFICATIONS));
          }
        } else {
          pendingDriverErrors.delete(info.address);
        }
      }
    }
    const selected = selectedAgent.value;
    if (selected) {
      const target = currentTarget(false);
      if (target?.agent === selected) {
        const view = memoryViews.value.get(selected);
        if (
          changedInstances.includes(selected) ||
          !view ||
          view.connection !== connectionEpoch ||
          view.identity !== agentIdentity(selected) ||
          (!view.loading && !view.loaded)
        ) {
          queryAgentDetails(target);
          void refreshMemoryView(target, changedInstances.includes(selected));
        }
      }
    }
    if (selected && selected !== agentUiAddress.value) requestAgentUi(selected);
    else if (!selected && agentUiAddress.value) {
      agentUiLoading.value = false;
      agentUiAddress.value = '';
      agentUiBundle.value = null;
      agentUiError.value = '';
    }
    reconcileAgentUsage();
  }
  function queryTarget(id: string, address?: string): Target | null {
    const query = recordQueries.get(id);
    recordQueries.delete(id);
    if (
      !query ||
      !queryContextValid(query) ||
      (address !== undefined && query.agent !== address)
    )
      return null;
    return { workspace: query.workspace, agent: query.agent };
  }
  function handleFull(event: Extract<ServerMessage, { type: 'agent.message.full.sync' }>) {
    const state = agentStates.value.find((a) => a.agent === event.address);
    if (!state) return;
    // Compaction inference is a transient Driver process, not transcript text.
    if (event.tag && 'compact' in event.tag) return;
    const key = `${event.address}:${event.generation}`;
    remember(completedStreams, key);
    const old = streams.value.get(key);
    // Backend skips assistant messages without body or tool calls. A
    // thinking-only or empty temporary full must not leave a stale row.
    const hasBody =
      typeof event.message.content === 'string' && event.message.content.trim().length > 0;
    const hasTools = Array.isArray(event.message.tool_calls) && event.message.tool_calls.length > 0;
    if (!hasBody && !hasTools) {
      if (old) {
        const next = new Map(streams.value);
        next.delete(key);
        streams.value = next;
      }
      return;
    }
    const completedAt = Date.now();
    const requestId = requestIdOfMessage(event.message) ?? event.generation;
    if (hasBody && event.message.stop_reason === 'completed')
      rememberReplyTime(event.address, requestId, completedAt, true);
    // full only corrects an existing temporary stream; Block messages are
    // displayed from evaluate results, never appended from full.
    if (!old) return;
    const workspace = workspaceKey(state.workspace);
    const row = decodeMessage(event.message);
    streams.value = new Map(streams.value).set(key, {
      ...old,
      ...row,
      key,
      id: event.generation,
      workspaceKey: workspace,
      agent: event.address,
      kind: 'stream',
      payload: event.message,
      timestamp: messageTime(event.message.tag?.created_at_ms) ||
        replyTimes.value.get(event.address)?.get(requestId) || completedAt,
      source: null,
      messageType: 'assistant',
      sequence: null,
      completed: true,
      tag: normalizeTag(event.tag ?? event.message.tag),
    });
  }
  const expectedTrue = (value: unknown): boolean => value === true;
  const expectedMessages = (value: unknown): boolean =>
    Array.isArray(value) && value.every(isBasicAgentMessage);
  const expectedObject = (value: unknown): boolean => isRecord(value);
  const expectedSnapshots = (value: unknown): boolean =>
    isRecord(value) &&
    isRecord(value.timeline) &&
    Array.isArray(value.snapshots) &&
    value.snapshots.every(isRecord);
  const expectedTurn = (value: unknown): boolean => typeof value === 'string' && value.trim().length > 0;
  function settleOperation(
    event: Extract<ServerMessage, { success: boolean }>,
    check: (data: unknown) => boolean,
  ) {
    if (!('id' in event)) return;
    const command = pending.get(event.id);
    if (!command) return;
    if (!commandContextValid(command)) {
      settle(event.id, null, 'Agent instance changed before the command result');
      return;
    }
    if (event.success === false) {
      settle(event.id, null, protocolFailure((event as { error: ProtocolError }).error));
      return;
    }
    const data = 'data' in event ? (event as { data?: unknown }).data : undefined;
    if (!check(data)) {
      settle(event.id, null, 'Malformed operation result');
      return;
    }
    settle(event.id, data);
  }
  function handleServerMessage(event: ServerMessage) {
    if ('id' in event) {
      const command = pending.get(event.id);
      if (command?.expectedType && command.expectedType !== event.type) {
        settle(event.id, null, `Received ${event.type} for a waiting ${command.expectedType}`);
        return;
      }
      if (command && !commandContextValid(command)) {
        settle(event.id, null, 'Agent instance changed before the command result');
        return;
      }
    }
    switch (event.type) {
      case 'connection.register.result':
        if (event.id !== registrationId) break;
        if (!event.success) {
          addLog('ERROR', event.error.message, 'ui.connect');
          connectionError.value = 'Connection registration failed';
          shouldReconnect = false;
          socket?.close();
          break;
        }
        registeredClient.value = event.client;
        connectionStatus.value = 'online';
        connectionError.value = '';
        agentStateReady.value = false;
        reconnectAttempt = 0;
        queryState();
        requestModelConfig();
        break;
      case 'resource.res':
        settle(
          event.id,
          event.success ? event.resources : null,
          event.success ? undefined : protocolFailure(event.error),
        );
        break;
      case 'workspace.res':
        if (listQueries.get(event.id) !== 'workspace.req') break;
        listQueries.delete(event.id);
        if (!event.success) {
          addLog('ERROR', event.error.message, 'ui.workspace');
          break;
        }
        workspaceSnapshots.value = event.workspaces;
        stateReady.value = true;
        projectSnapshots();
        settle(event.id, event.workspaces);
        break;
      case 'workspace.sync':
        workspaceSnapshots.value = event.workspaces;
        stateReady.value = true;
        projectSnapshots();
        break;
      case 'agent.res':
        if (listQueries.get(event.id) !== 'agent.req') break;
        listQueries.delete(event.id);
        if (!event.success) {
          addLog('ERROR', event.error.message, 'ui.agent');
          break;
        }
        activeAgentInfos.value = event.agents;
        agentStateReady.value = true;
        pruneAgentState();
        projectSnapshots();
        settle(event.id, event.agents);
        break;
      case 'agent.sync':
        activeAgentInfos.value = event.agents;
        agentStateReady.value = true;
        pruneAgentState();
        projectSnapshots();
        break;
      case 'workspace.create.result':
      case 'workspace.delete.result':
      case 'workspace.rename.result':
      case 'agent.rename.result':
      case 'agent.start.result':
      case 'agent.stop.result':
      case 'agent.archive.result':
        settle(event.id, null, event.success ? undefined : protocolFailure(event.error));
        break;
      case 'agent.turn.abort.result': {
        if (!pending.has(event.id)) break;
        const guard = abortGuards.value.get(event.id);
        if (!event.success && guard) guard.failed = true;
        settle(event.id, null, event.success ? undefined : protocolFailure(event.error));
        if (!event.success) queryState();
        break;
      }
      case 'model.config.res': {
        if (!modelConfigQueries.delete(event.id)) break;
        modelConfigLoading.value = false;
        if (!event.success) {
          modelConfigError.value = event.error.message;
          addLog('ERROR', event.error.message, 'ui.models');
          break;
        }
        modelConfigContent.value = event.content;
        modelConfigError.value = '';
        break;
      }
      case 'model.config.sync':
        modelConfigContent.value = event.content;
        if (event.error) {
          modelConfigError.value = event.error.message;
          addLog('ERROR', event.error.message, 'ui.models');
        } else {
          modelConfigError.value = '';
        }
        break;
      case 'model.config.update.result':
        settle(event.id, null, event.success ? undefined : protocolFailure(event.error));
        break;
      case 'agent.turn.res': {
        const query = queryTarget(event.id);
        if (!query) break;
        if (!event.success) {
          addLog('ERROR', event.error.message);
          break;
        }
        if (query.agent !== event.state.address) break;
        turnStates.value.set(targetKey(query), event.state.turn);
        projectSnapshots();
        break;
      }
      case 'agent.turn.sync':
        if (matchesTarget({ agent: event.address })) {
          turnStates.value.set(`${event.address}`, event.turn);
          projectSnapshots();
        }
        break;
      case 'agent.task.res': {
        if (!queryTarget(event.id, event.address)) break;
        if (event.success)
          taskStates.value = new Map(taskStates.value).set(`${event.address}`, event.tasks);
        else addLog('ERROR', event.error.message);
        break;
      }
      case 'agent.task.sync':
        if (matchesTarget({ agent: event.address }))
          taskStates.value = new Map(taskStates.value).set(`${event.address}`, event.tasks);
        break;
      case 'agent.usage.res':
        handleAgentUsageRes(event);
        break;
      case 'agent.usage.sync':
        handleAgentUsageSync(event);
        break;
      case 'agent.message.send.result':
      case 'agent.driver.send.result':
      case 'agent.wrapper.set.result':
      case 'agent.config.update.result':
      case 'agent.config.set.result':
      case 'agent.config.delete.result':
      case 'agent.model.set.result':
      case 'agent.block.create.result':
      case 'agent.block.set.result':
      case 'agent.block.edit.result':
      case 'agent.block.append.result':
      case 'agent.block.snapshot.result':
      case 'agent.block.restore.result':
      case 'agent.turn.finish.result':
      case 'agent.tool.import.result':
        settleOperation(event, expectedTrue);
        break;
      case 'agent.evaluate.result':
      case 'agent.tool.call.result':
        settleOperation(event, expectedMessages);
        break;
      case 'agent.block.read.result':
        settleOperation(event, isAgentBlockDocument);
        break;
      case 'agent.config.read.result':
        settleOperation(event, isAgentConfigDocument);
        break;
      case 'agent.config.get.result':
        settleOperation(event, expectedObject);
        break;
      case 'agent.block.snapshots.result':
        settleOperation(event, expectedSnapshots);
        break;
      case 'agent.turn.start.result':
        settleOperation(event, expectedTurn);
        break;
      case 'agent.ui.res': {
        const requested = uiQueries.get(event.id);
        uiQueries.delete(event.id);
        if (
          !requested ||
          requested.address !== event.address ||
          requested.connection !== connectionEpoch ||
          requested.identity !== agentIdentity(event.address)
        )
          break;
        if (event.address !== agentUiAddress.value) break;
        agentUiLoading.value = false;
        if (!event.success) {
          addLog('ERROR', `${event.error.code}: ${event.error.message}`, 'ui.agent-ui');
          agentUiError.value = agentUiFailure(event.error);
          break;
        }
        agentUiBundle.value = event.ui;
        agentUiError.value = '';
        break;
      }
      case 'agent.ui.sync':
        if (event.address !== agentUiAddress.value) break;
        agentUiLoading.value = false;
        if (event.error) {
          addLog('ERROR', `${event.error.code}: ${event.error.message}`, 'ui.agent-ui');
          agentUiError.value = agentUiFailure(event.error);
          break;
        }
        agentUiError.value = '';
        agentUiBundle.value = event.ui;
        break;
      case 'agent.log.res':
      case 'agent.mcl.res': {
        const window = recordQueries.get(event.id)?.timeWindow;
        const query = queryTarget(event.id, event.address);
        if (!query) break;
        if (window !== undefined && event.type === 'agent.mcl.res') {
          if (event.success) {
            indexReplyTimes(query.agent, event.records);
            auditWindows.set(query.agent, { limit: window, before: event.next_before_sequence });
            const view = memoryViews.value.get(query.agent);
            if (view && view.limit > window && connected()) queryReplyTimes(query, view);
          } else addLog('WARN', event.error.message, 'ui.message-time');
          break;
        }
        if (!event.success) {
          addLog('ERROR', event.error.message);
          break;
        }
        if (event.type === 'agent.log.res') {
          mergeLogs(query, event.records);
          logCursors.value.set(query.agent, event.next_before_sequence);
        } else mergeAudits(query, event.records);
        break;
      }
      case 'agent.log.sync':
        if (matchesTarget({ agent: event.address }))
          mergeLogs({ agent: event.address }, event.records);
        break;
      case 'agent.mcl.sync':
        if (matchesTarget({ agent: event.address }))
          mergeAudits({ agent: event.address }, event.records);
        break;
      case 'agent.driver.notify':
        handleDriverNotification(event);
        break;
      case 'agent.block.sync':
        if (!matchesTarget({ agent: event.address })) break;
        if ((blockSyncRevisions.get(event.address) ?? -1n) >= event.revision) break;
        blockSyncRevisions.set(event.address, event.revision);
        if (previousDriverPhases.get(event.address) === 'compact') break;
        if (selectedAgent.value === event.address && selectedAgentReady.value)
          markMemoryDirty(event.address);
        break;
      case 'agent.message.chunk.sync':
        handleChunk(event);
        break;
      case 'agent.message.full.sync':
        handleFull(event);
        break;
    }
  }
  function dropStreamGeneration(address: string, generation: string) {
    const key = `${address}:${generation}`;
    // Mark even a not-yet-seen generation so a late chunk cannot open a row.
    remember(completedStreams, key);
    const stream = streams.value.get(key);
    if (!stream || stream.completed) return;
    const next = new Map(streams.value);
    next.delete(key);
    streams.value = next;
  }

  function handleDriverNotification(
    event: Extract<ServerMessage, { type: 'agent.driver.notify' }>,
  ) {
    if (!matchesTarget({ agent: event.address })) return;
    const existing = driverNotifications.value.get(event.address) ?? [];
    const notification: DriverNotification = {
      id: randomId(),
      timestamp: Date.now(),
      value: event.value,
    };
    driverNotifications.value = new Map(driverNotifications.value).set(event.address, [
      ...existing,
      notification,
    ].slice(-MAX_NOTIFICATIONS));
    const notice = driverErrorNotice(event.value);
    if (notice) {
      // Errors are one-time events and do not imply that the turn ended.
      // Retire only the generation named by the host inference request id.
      if (notice.request_id) dropStreamGeneration(event.address, notice.request_id);
      const state = agentStates.value.find((candidate) => candidate.agent === event.address);
      if (driverPhase(state?.driver_state) === 'failed') {
        pendingDriverErrors.delete(event.address);
        const visible = visibleDriverErrors.value.get(event.address) ?? [];
        if (!visible.some((item) => item.id === notification.id))
          visibleDriverErrors.value = new Map(visibleDriverErrors.value).set(event.address, [
            ...visible,
            notification,
          ].slice(-MAX_NOTIFICATIONS));
      } else {
        // Retrying failures report before the phase update. Keep only the
        // latest candidate and show it when the Driver settles on failed.
        pendingDriverErrors.set(event.address, notification);
      }
      addLog(
        'ERROR',
        `${notice.code ?? 'Driver error'}: ${notice.message}`,
        event.address,
        notice.request_id ? [{ name: 'request_id', value: notice.request_id }] : [],
      );
    } else {
      addLog('INFO', 'Driver notification', event.address);
    }
  }
  function dismissDriverNotification(id: string) {
    const notifications = new Map(driverNotifications.value);
    for (const [address, list] of notifications) {
      if (!list.some((item) => item.id === id)) continue;
      notifications.set(
        address,
        list.filter((item) => item.id !== id),
      );
    }
    driverNotifications.value = notifications;
    const visible = new Map(visibleDriverErrors.value);
    for (const [address, list] of visible) {
      if (!list.some((item) => item.id === id)) continue;
      visible.set(
        address,
        list.filter((item) => item.id !== id),
      );
    }
    visibleDriverErrors.value = visible;
    for (const [address, notification] of pendingDriverErrors)
      if (notification.id === id) pendingDriverErrors.delete(address);
  }
  function loadLogHistory() {
    if (!selectedAgent.value) return;
    const before = logCursors.value.get(selectedAgent.value);
    if (before !== null) queryRecords('log', before === undefined ? {} : { before_sequence: before });
  }
  function mergeLogs(target: Pick<Target, 'agent'>, records: AgentLogRecord[]) {
    const key = targetKey(target);
    const rows = new Map((agentLogs.value.get(key) ?? []).map((r) => [r.sequence, r]));
    for (const row of records) rows.set(row.sequence, row);
    agentLogs.value = new Map(agentLogs.value).set(
      key,
      [...rows.values()].sort((a, b) => a.sequence - b.sequence),
    );
  }
  function indexReplyTimes(address: string, records: AgentMclRecord[]) {
    const creator = activeAgentInfos.value.find((a) => a.address === address)?.creator.address;
    let append = 0;
    let start = 0;
    for (const { content, payload, created_at_ms, turn, source } of records) {
      if (!isRecord(payload)) continue;
      if (content === 'inference' && payload.succeeded === true && typeof payload.id === 'string')
        rememberReplyTime(address, payload.id, created_at_ms);
      if (source !== creator) continue;
      // A continue request starts without an append. Never borrow a timestamp
      // across an intervening operation, a tool batch or an earlier turn.
      if (content === 'turn.start') {
        start = payload.succeeded === true ? append : 0;
      } else if (content === 'inference' && start && turn && payload.succeeded === true &&
                 typeof payload.id === 'string') {
        if (!userTimes.value.has(address)) userTimes.value.set(address, new Map());
        const starts = userTimes.value.get(address)!;
        starts.set(payload.id, start);
        if (starts.size > MEMORY_MAX_WINDOW) starts.delete(starts.keys().next().value!);
        start = 0;
      } else if (content === 'turn.finish' || content === 'block.append' || content === 'toolcall') {
        start = 0;
      }
      append = content === 'block.append' && turn === null && payload.succeeded === true
        ? messageTime(created_at_ms) : 0;
    }
  }
  function mergeAudits(target: Pick<Target, 'agent'>, records: AgentMclRecord[]) {
    const key = targetKey(target);
    const rows = new Map((mclRecords.value.get(key) ?? []).map((r) => [r.sequence, r]));
    for (const row of records) rows.set(row.sequence, row);
    const ordered = [...rows.values()].sort((a, b) => a.sequence - b.sequence);
    mclRecords.value = new Map(mclRecords.value).set(key, ordered);
    // Live operations often arrive in separate sync frames. Include preceding
    // operations without walking the entire audit history on each update.
    if (records.some((record) => record.content === 'inference')) {
      indexReplyTimes(target.agent, records);
      indexReplyTimes(target.agent, ordered.slice(-MEMORY_PAGE_SIZE));
    }
  }
  async function workspaceRequest(message: ClientMessage) {
    if (workspaceOperationPending.value)
      throw new Error('Wait for the current workspace operation');
    workspaceOperationPending.value = true;
    workspaceNotice.value = '';
    try {
      return await request(message);
    } catch (error) {
      const detail = error instanceof Error ? error.message : String(error);
      addLog('ERROR', detail, 'ui.workspace');
      workspaceNotice.value = 'Workspace operation failed';
      throw error;
    } finally {
      workspaceOperationPending.value = false;
    }
  }
  async function createWorkspace(payload: {
    address: string;
    alias: string;
    project_root: string;
  }) {
    await workspaceRequest({ type: 'workspace.create', id: randomId(), message: payload });
    workspaceNotice.value = 'Workspace created.';
    sendQuery('workspace.req');
  }
  async function renameWorkspaceAlias(address: string, alias: string) {
    await workspaceRequest({
      type: 'workspace.rename',
      id: randomId(),
      message: { address, alias },
    });
    workspaceNotice.value = 'Workspace alias updated.';
    sendQuery('workspace.req');
  }
  async function renameAgentAlias(workspace: string, agentId: string, alias: string | null) {
    await workspaceRequest({
      type: 'agent.rename',
      id: randomId(),
      message: { workspace, agent_id: agentId, alias },
    });
    workspaceNotice.value = 'Agent alias updated.';
    sendQuery('workspace.req');
  }
  async function deleteWorkspace(address: string) {
    await workspaceRequest({ type: 'workspace.delete', id: randomId(), message: { address } });
    workspaceNotice.value = 'Workspace deleted.';
    sendQuery('workspace.req');
    sendQuery('agent.req');
  }
  async function startAgentExisting(workspace: string, nodeName: string) {
    await workspaceRequest({
      type: 'agent.start',
      id: randomId(),
      message: { mode: 'existing', workspace, node_name: nodeName },
    });
    workspaceNotice.value = 'Agent start requested.';
    sendQuery('workspace.req');
    sendQuery('agent.req');
  }
  async function startAgentNew(
    workspace: string,
    toolPath: string,
    argumentsValue: Record<string, unknown>,
  ) {
    await workspaceRequest({
      type: 'agent.start',
      id: randomId(),
      message: { mode: 'new', workspace, tool_path: toolPath, arguments: argumentsValue },
    });
    workspaceNotice.value = 'Agent start requested.';
    sendQuery('workspace.req');
    sendQuery('agent.req');
  }
  async function stopAgent(address: string) {
    await workspaceRequest({ type: 'agent.stop', id: randomId(), message: { address } });
    workspaceNotice.value = 'Agent stop requested.';
    sendQuery('workspace.req');
    sendQuery('agent.req');
  }
  async function archiveAgent(workspace: string, nodeName: string) {
    await workspaceRequest({
      type: 'agent.archive',
      id: randomId(),
      message: { workspace, node_name: nodeName },
    });
    workspaceNotice.value = 'Agent archived.';
    sendQuery('workspace.req');
  }
  async function queryResources(
    message: {
      type?: ResourceType;
      scope?: string;
      name?: string;
    } = {},
  ) {
    return request({ type: 'resource.req', id: randomId(), message });
  }
  function clearLogs() {
    logs.value = [];
  }
  return {
    workspaceSnapshots,
    activeAgentInfos,
    taskStates,
    toolDefinitions,
    agentLogs,
    mclRecords,
    selectedMclEntries,
    agentLogHistoryLoaded,
    loadLogHistory,
    modelConfigContent,
    modelConfigError,
    modelConfigLoading,
    modelOptions,
    requestModelConfig,
    updateModelConfig,
    selectModel,
    compactContext,
    continueAgent,
    sendAgentDriver,
    selectedSessionLogs,
    selectedMemoryView,
    selectedMemoryError,
    selectedCanContinue,
    memoryHasOlder,
    loadOlderHistory,
    refreshMemoryView,
    refreshAgentView,
    queryRecords,
    endpoint,
    connectionStatus,
    registeredClient,
    stateReady,
    agentStateReady,
    connectionError,
    agentUiBundle,
    agentUiError,
    agentUiAddress,
    agentUiLoading,
    refreshAgentUi,
    definitions,
    runtimeWorkspaces,
    workspaces,
    selectedDefinition,
    selectedRuntimeWorkspace,
    workspaceOperationPending,
    workspaceNotice,
    createWorkspace,
    deleteWorkspace,
    renameWorkspaceAlias,
    renameAgentAlias,
    startAgentExisting,
    startAgentNew,
    stopAgent,
    archiveAgent,
    queryResources,
    sidebarTree,
    toggleWorkspace,
    selectedWorkspaceKey,
    selectedWorkspace,
    selectedAgent,
    selectedAgentName,
    selectedAgentState,
    selectedAgentReady,
    selectedAgentIdle,
    selectedAgentWorking,
    selectedDriverState,
    selectedDriverNotifications,
    selectedDriverErrors,
    dismissDriverNotification,
    abortPending,
    canAbortTurn,
    abortTurn,
    lastFailures,
    visibleMessages,
    tokenUsage,
    contextTokens,
    contextWindowTokens,
    selectedAgentUsage,
    selectedAgentUsageError,
    logs,
    connect,
    disconnect,
    selectWorkspace,
    selectAgent,
    sendMessage,
    evaluateAgent,
    captureAgentTarget,
    setAgentWrapper,
    readAgentConfig,
    updateAgentConfig,
    getAgentConfig,
    setAgentConfig,
    deleteAgentConfig,
    setAgentModel,
    createAgentBlock,
    setAgentBlock,
    readAgentBlock,
    editAgentBlockMessage,
    appendAgentBlock,
    snapshotAgentBlock,
    listAgentBlockSnapshots,
    restoreAgentBlock,
    startAgentTurn,
    finishAgentTurn,
    importAgentTool,
    callAgentTools,
    toolOptions,
    sandboxOptions,
    clearLogs,
    handleServerMessage,
  };
});
