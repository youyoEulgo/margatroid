export interface WorkspaceRef {
  id: string;
  name: string;
  project_root: string;
}
export type WorkspaceReference = WorkspaceRef | string;
export type WorkspaceStatus = 'running' | 'deleting' | 'error';
export interface WorkspaceInfo extends WorkspaceRef {
  definition_path: string;
  status: WorkspaceStatus;
  agents: string[];
  error?: ProtocolError | null;
  member_failures?: { agent: string; driver: string; error: string }[];
}
export interface AgentDefinition {
  name: string;
  driver: string;
  home_root: string;
}
export interface WorkspaceDefinition {
  /** Optional legacy display name; new definitions derive it from the address. */
  name?: string;
  project_root: string;
  agents: AgentDefinition[];
}
export interface WorkspaceConfig {
  path: string;
  cache: WorkspaceDefinition;
}
export interface ClientInfo {
  name: string;
  client_type: 'webui';
}
export interface ProtocolError {
  code: string;
  message: string;
  details?: unknown;
}
export interface TokenUsage {
  input_tokens: number;
  output_tokens: number;
  cache_hit_tokens: number | null;
}
export interface AgentTokenUsage {
  input_tokens: bigint;
  output_tokens: bigint;
  cache_hit_tokens: bigint;
  cache_reported_input_tokens: bigint;
  inference_count: bigint;
}
export type StopReason = 'completed' | 'tool_calls' | 'length' | 'content_filter';
export interface ToolCall {
  id: string;
  tool_name: string;
  arguments: string;
}
export interface UserImage {
  media_type: string;
  data: string;
}
interface AgentMessageBase {
  sequence?: number;
  tag?: AgentTag;
  extension?: Record<string, unknown>;
}
export type BasicAgentMessage = AgentMessageBase &
  (
    | { type: 'system'; content: string }
    | { type: 'user'; content: string; data?: UserImage[] }
    | {
        type: 'assistant';
        request_id?: string | null;
        content?: string | null;
        reasoning?: string | null;
        tool_calls?: ToolCall[];
        usage?: TokenUsage | null;
        stop_reason?: StopReason;
      }
    | {
        type: 'tool_call';
        data?: UserImage[];
        tool_call_id: string;
        tool_name: string;
        content: string;
        failed: boolean;
      }
  );
type WithoutSequence<T> = T extends unknown ? Omit<T, 'sequence'> : never;
export type RequestAgentMessage = WithoutSequence<BasicAgentMessage>;
export type AgentMessage =
  | BasicAgentMessage
  | (AgentMessageBase & {
      type: 'error';
      message: string;
      request_id?: string | null;
      code?: string;
      details?: unknown;
    })
  | (AgentMessageBase & { type: 'inject'; messages: BasicAgentMessage[] })
  | (AgentMessageBase & { type: 'tag'; tag: AgentTag });
export interface AgentCreator {
  address: string;
  task_id: string;
}
export interface AgentTag {
  token?: string;
  inference?: unknown;
  compact?: unknown;
  retry?: { attempt?: number; total?: number; delay_ms?: number } & Record<string, unknown>;
  [key: string]: unknown;
}
export interface AgentState {
  workspace: WorkspaceRef;
  agent: string;
  creator?: AgentCreator | null;
  status: 'starting' | 'running' | 'closing';
  turn: string | null;
  sandbox: string | null;
  tools: string[];
  sandboxes: string[];
  model?: AgentModel | null;
  queued_commands: number;
  pending_command: string | null;
  context_window_tokens?: number | null;
  error?: ProtocolError | null;
}
export interface HistoryMessage {
  sequence: number;
  turn: string | null;
  type?: string;
  source?: string;
  kind: string;
  content: string;
  payload: unknown;
  created_at_ms: number;
}
export interface AgentHistory {
  workspace: WorkspaceRef;
  agent: string;
  messages: HistoryMessage[];
}
export interface BackendState {
  workspace_definitions: WorkspaceConfig[];
  workspaces: WorkspaceInfo[];
  agents: AgentState[];
  histories: AgentHistory[];
}
export interface LogRecord {
  timestamp_millis: number;
  level: string;
  target: string;
  message: string;
  fields: { name: string; value: string }[];
  spans?: string[];
}
export interface AgentRegistration {
  id: string;
  parent_node: string;
  node_name: string | null;
  alias: string | null;
  category: 'normal' | 'temporary' | 'archived';
  tool_path: string;
  tool_arguments: Record<string, unknown>;
  previous_node_name: string | null;
  previous_alias: string | null;
}
export interface WorkspaceSnapshot {
  address: string;
  alias: string;
  project_root: string;
  status: WorkspaceStatus;
  agents: AgentRegistration[];
}
export type ResourceType = 'driver' | 'tool' | 'message' | 'wrapper';
export interface ResourceItem {
  address: string;
  type: ResourceType;
  scope: string;
  name: string;
  tag: string;
  path: string;
  tool_path: string | null;
}
export interface AgentTool {
  alias: string;
  script_path: string;
  description: string;
  input_schema: unknown;
  owner_task_id: string | null;
  binding: unknown;
}
export interface AgentSandbox {
  alias: string;
  path: string;
}
export interface AgentModel {
  id: string;
  model: string;
  provider: string;
  api_type: string;
  context_window_tokens: number;
  thinking: string | null;
  reasoning_effort: string | null;
}
export interface AgentInfo {
  address: string;
  workspace: string;
  creator: AgentCreator;
  status: 'starting' | 'running' | 'closing';
  tools: AgentTool[];
  sandboxes: AgentSandbox[];
  sandbox: string | null;
  model: AgentModel | null;
  error: ProtocolError | null;
}
export interface AgentTarget {
  address: string;
}
export interface AgentUiFile {
  path: string;
  media_type: string;
  data: string;
}
export interface AgentUiBundle {
  revision: string;
  entry: string;
  files: AgentUiFile[];
}
export interface TurnState extends AgentTarget {
  turn: string | null;
}
export interface TaskSnapshot {
  task_id: string;
  call_id: string;
  alias: string;
  returned: boolean;
  output: unknown[];
  error: ProtocolError | null;
}
export interface AgentLogRecord {
  sequence: number;
  created_at_ms: number;
  level: string;
  source: string;
  stage: string;
  message: string;
  details_json: unknown;
  context_json: unknown;
  origin: string | null;
  raw_error: string | null;
  traceback: string | null;
}
export interface AgentMclRecord {
  sequence: number;
  created_at_ms: number;
  source: string;
  turn: string | null;
  content: string;
  payload: unknown;
}
export interface RangeQuery {
  before_sequence?: number;
  after_sequence?: number;
  limit?: number;
}
export interface AgentMessagesRequest {
  address: string;
  messages: RequestAgentMessage[];
}
export interface AgentEvaluateRequest {
  address: string;
  expression: string;
}
export interface AgentConfigDocument {
  content: string;
  revision: string;
}
export interface AgentConfigSetRequest {
  address: string;
  path: string;
  value: unknown;
}
export interface AgentConfigDeleteRequest {
  address: string;
  path: string;
}
export interface AgentModelSetRequest {
  address: string;
  parameters: Record<string, unknown>;
}
export interface AgentBlockCreateRequest {
  address: string;
  block: string;
  temporary?: boolean;
}
export interface AgentBlockMessagesRequest {
  address: string;
  block: string;
  messages: RequestAgentMessage[];
}
export interface AgentBlockDocument {
  messages: BasicAgentMessage[];
  revision: string;
}
export interface AgentBlockEditRequest extends AgentBlockRequest {
  index: number;
  revision: string;
  messages: [] | [RequestAgentMessage];
}
export interface AgentBlockRequest {
  address: string;
  block: string;
}
export interface AgentBlockRestoreRequest {
  address: string;
  block: string;
  id: number | bigint;
}
export interface AgentToolImportRequest {
  address: string;
  alias: string;
  locator: string;
}
export interface AgentToolCallRequest {
  address: string;
  messages: RequestAgentMessage[];
  turn?: string;
}
export interface BlockSnapshotsData {
  timeline: Record<string, unknown>;
  snapshots: Record<string, unknown>[];
}
export type ClientMessage =
  | { type: 'connection.register'; id: string; message: { client_type: string; name?: string } }
  | { type: 'workspace.req' | 'agent.req'; id: string; message: Record<string, never> }
  | {
      type: 'resource.req';
      id: string;
      message: { type?: ResourceType; scope?: string; name?: string };
    }
  | {
      type: 'workspace.create';
      id: string;
      message: { address: string; alias: string; project_root: string };
    }
  | { type: 'workspace.delete'; id: string; message: { address: string } }
  | { type: 'workspace.rename'; id: string; message: { address: string; alias: string } }
  | {
      type: 'agent.rename';
      id: string;
      message: { workspace: string; agent_id: string; alias: string | null };
    }
  | {
      type: 'agent.start';
      id: string;
      message:
        | { mode: 'existing'; workspace: string; node_name: string }
        | { mode: 'new'; workspace: string; tool_path: string; arguments: Record<string, unknown> };
    }
  | { type: 'agent.stop'; id: string; message: { address: string } }
  | { type: 'agent.archive'; id: string; message: { workspace: string; node_name: string } }
  | {
      type: 'agent.turn.req' | 'agent.task.req';
      id: string;
      message: AgentTarget;
    }
  | { type: 'agent.usage.req'; id: string; message: AgentTarget }
  | {
      type: 'agent.history.req' | 'agent.log.req' | 'agent.mcl.req';
      id: string;
      message: AgentTarget & RangeQuery;
    }
  | { type: 'agent.ui.req'; id: string; message: AgentTarget }
  | { type: 'agent.turn.abort'; id: string; message: AgentTarget & { turn: string } }
  | { type: 'model.config.req'; id: string; message: Record<string, never> }
  | { type: 'model.config.update'; id: string; message: { content: string } }
  | { type: 'agent.message.send'; id: string; message: AgentMessagesRequest }
  | { type: 'agent.evaluate'; id: string; message: AgentEvaluateRequest }
  | { type: 'agent.config.get'; id: string; message: AgentTarget }
  | { type: 'agent.config.read'; id: string; message: AgentTarget }
  | { type: 'agent.config.update'; id: string; message: AgentTarget & AgentConfigDocument }
  | { type: 'agent.wrapper.set'; id: string; message: AgentTarget & { alias: string | null } }
  | { type: 'agent.config.set'; id: string; message: AgentConfigSetRequest }
  | { type: 'agent.config.delete'; id: string; message: AgentConfigDeleteRequest }
  | { type: 'agent.model.set'; id: string; message: AgentModelSetRequest }
  | { type: 'agent.block.create'; id: string; message: AgentBlockCreateRequest }
  | { type: 'agent.block.read'; id: string; message: AgentBlockRequest }
  | { type: 'agent.block.edit'; id: string; message: AgentBlockEditRequest }
  | { type: 'agent.block.set'; id: string; message: AgentBlockMessagesRequest }
  | { type: 'agent.block.append'; id: string; message: AgentBlockMessagesRequest }
  | { type: 'agent.block.snapshot'; id: string; message: AgentBlockRequest }
  | { type: 'agent.block.snapshots'; id: string; message: AgentBlockRequest }
  | { type: 'agent.block.restore'; id: string; message: AgentBlockRestoreRequest }
  | { type: 'agent.turn.start'; id: string; message: AgentTarget }
  | { type: 'agent.turn.finish'; id: string; message: AgentTarget & { turn: string } }
  | { type: 'agent.wake'; id: string; message: AgentTarget }
  | { type: 'agent.tool.import'; id: string; message: AgentToolImportRequest }
  | { type: 'agent.tool.call'; id: string; message: AgentToolCallRequest };
type Failure = { success: false; error: ProtocolError };
type Receipt = { id: string } & ({ success: true } | Failure);
type OperationResult<T> = { id: string } & ({ success: true; data: T } | Failure);
type Page<T> = { id: string } & AgentTarget &
  (
    | {
        success: true;
        records: T[];
        next_before_sequence: number | null;
        next_after_sequence: number | null;
      }
    | Failure
  );
export type ServerMessage =
  | ({ type: 'connection.register.result'; id: string } & (
      { success: true; client: ClientInfo } | Failure
    ))
  | ({ type: 'workspace.res'; id: string } & (
      { success: true; workspaces: WorkspaceSnapshot[] } | Failure
    ))
  | { type: 'workspace.sync'; workspaces: WorkspaceSnapshot[] }
  | ({ type: 'resource.res'; id: string } & (
      { success: true; resources: ResourceItem[] } | Failure
    ))
  | ({ type: 'agent.res'; id: string } & ({ success: true; agents: AgentInfo[] } | Failure))
  | { type: 'agent.sync'; agents: AgentInfo[] }
  | ({
      type:
        | 'workspace.create.result'
        | 'workspace.delete.result'
        | 'workspace.rename.result'
        | 'agent.rename.result'
        | 'agent.start.result'
        | 'agent.stop.result'
        | 'agent.archive.result'
        | 'agent.turn.abort.result';
    } & Receipt)
  | ({ type: 'agent.turn.res'; id: string } & ({ success: true; state: TurnState } | Failure))
  | ({ type: 'agent.turn.sync' } & TurnState)
  | ({ type: 'agent.task.res'; id: string } & AgentTarget &
      ({ success: true; tasks: TaskSnapshot[] } | Failure))
  | ({ type: 'agent.task.sync'; tasks: TaskSnapshot[] } & AgentTarget)
  | ({ type: 'agent.usage.res'; id: string } & AgentTarget &
      ({ success: true; revision: bigint; usage: AgentTokenUsage } | Failure))
  | ({ type: 'agent.usage.sync'; revision: bigint; usage: AgentTokenUsage } & AgentTarget)
  | ({ type: 'agent.history.res' } & Page<HistoryMessage>)
  | ({ type: 'agent.log.res' } & Page<AgentLogRecord>)
  | ({ type: 'agent.mcl.res' } & Page<AgentMclRecord>)
  | ({ type: 'agent.log.sync'; records: AgentLogRecord[] } & AgentTarget)
  | ({ type: 'agent.mcl.sync'; records: AgentMclRecord[] } & AgentTarget)
  | ({ type: 'agent.ui.res'; id: string } & AgentTarget &
      ({ success: true; ui: AgentUiBundle | null } | Failure))
  | {
      type: 'agent.ui.sync';
      address: string;
      ui: AgentUiBundle | null;
      error: ProtocolError | null;
    }
  | ({
      type: 'agent.message.chunk.sync';
      turn: string | null;
      tag: AgentTag | null;
      generation: string;
      sequence: number;
      content: string;
      reasoning: string;
    } & AgentTarget)
  | ({
      type: 'agent.message.full.sync';
      turn: string | null;
      tag: AgentTag | null;
      generation: string | null;
      history_sequence: number | null;
      message: AgentMessage;
      error: ProtocolError | null;
    } & AgentTarget)
  | ({ type: 'agent.message.send.result' } & OperationResult<true>)
  | ({ type: 'agent.evaluate.result' } & OperationResult<BasicAgentMessage[]>)
  | ({ type: 'agent.config.get.result' } & OperationResult<Record<string, unknown>>)
  | ({ type: 'agent.config.read.result' } & OperationResult<AgentConfigDocument>)
  | ({ type: 'agent.config.update.result' } & OperationResult<true>)
  | ({ type: 'agent.wrapper.set.result' } & OperationResult<true>)
  | ({ type: 'agent.config.set.result' } & OperationResult<true>)
  | ({ type: 'agent.config.delete.result' } & OperationResult<true>)
  | ({ type: 'agent.model.set.result' } & OperationResult<true>)
  | ({ type: 'agent.block.create.result' } & OperationResult<true>)
  | ({ type: 'agent.block.read.result' } & OperationResult<AgentBlockDocument>)
  | ({ type: 'agent.block.edit.result' } & OperationResult<true>)
  | ({ type: 'agent.block.set.result' } & OperationResult<true>)
  | ({ type: 'agent.block.append.result' } & OperationResult<true>)
  | ({ type: 'agent.block.snapshot.result' } & OperationResult<true>)
  | ({ type: 'agent.block.snapshots.result' } & OperationResult<BlockSnapshotsData>)
  | ({ type: 'agent.block.restore.result' } & OperationResult<true>)
  | ({ type: 'agent.turn.start.result' } & OperationResult<string>)
  | ({ type: 'agent.turn.finish.result' } & OperationResult<true>)
  | ({ type: 'agent.wake.result' } & OperationResult<true>)
  | ({ type: 'agent.tool.import.result' } & OperationResult<true>)
  | ({ type: 'agent.tool.call.result' } & OperationResult<BasicAgentMessage[]>)
  | ({ type: 'model.config.res'; id: string } & ({ success: true; content: string } | Failure))
  | { type: 'model.config.sync'; content: string | null; error: ProtocolError | null }
  | ({ type: 'model.config.update.result'; id: string } & ({ success: true } | Failure));

export function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}
export function errorMessage(value: unknown): string {
  return isRecord(value) && typeof value.message === 'string'
    ? value.message
    : typeof value === 'string'
      ? value
      : 'Unknown backend error';
}
const string = (value: unknown): value is string => typeof value === 'string';
const nullableString = (value: unknown): boolean => value === null || string(value);
const optionalNullableString = (value: unknown): boolean =>
  value === undefined || nullableString(value);
const integer = (value: unknown): boolean =>
  typeof value === 'number' && Number.isSafeInteger(value) && value >= 0;
const positiveInteger = (value: unknown): boolean => integer(value) && (value as number) >= 1;
const control = /\p{Cc}/u;
const identifier = (value: unknown): value is string =>
  string(value) && value.length > 0 && value.length <= 512 && !/^\s*$/u.test(value) && !control.test(value);
const nodePath = (value: unknown): value is string =>
  string(value) &&
  value.length <= 4096 &&
  /^\/(?:$|(?!(?:\.{1,2})(?:\/|$))[^/\\:\p{Cc}]+(?:\/(?!(?:\.{1,2})(?:\/|$))[^/\\:\p{Cc}]+)*)$/u.test(
    value,
  );
const absolutePath = (value: unknown): value is string =>
  string(value) &&
  value.length > 0 &&
  value.startsWith('/') &&
  !control.test(value) &&
  !value.split('/').some((part) => part === '.' || part === '..');
const resourceSegment = (value: unknown): value is string =>
  string(value) &&
  value.length > 0 &&
  value !== '.' &&
  value !== '..' &&
  !/[\\/:]/u.test(value) &&
  !control.test(value);
const resourceAddress = (value: unknown): value is string =>
  string(value) &&
  /^(?:driver|tool|message|wrapper):(?!\.{1,2}\/)[^/\\:\p{Cc}]+\/(?!\.{1,2}:)[^/\\:\p{Cc}]+:(?!\.{1,2}$)[^/\\:\p{Cc}]+$/u.test(
    value,
  );
const protocolError = (v: unknown): boolean => isRecord(v) && string(v.code) && string(v.message);
const target = (v: Record<string, unknown>): boolean => nodePath(v.address);
const errorOrNull = (v: unknown): boolean => v === null || protocolError(v);
const agentRegistration = (v: unknown): boolean => {
  if (!isRecord(v)) return false;
  const normal = v.category === 'normal';
  const nodeName = normal
    ? string(v.node_name) &&
      v.node_name.length > 0 &&
      !v.node_name.startsWith('~temporary-') &&
      resourceSegment(v.node_name)
    : v.node_name === null;
  const previousNode =
    v.previous_node_name === null ||
    (string(v.previous_node_name) &&
      v.previous_node_name.length > 0 &&
      !v.previous_node_name.startsWith('~temporary-') &&
      resourceSegment(v.previous_node_name));
  return (
    identifier(v.id) &&
    nodePath(v.parent_node) &&
    nodeName &&
    (v.alias === null || (identifier(v.alias) && !/^\s*$/u.test(v.alias))) &&
    ['normal', 'temporary', 'archived'].includes(String(v.category)) &&
    absolutePath(v.tool_path) &&
    isRecord(v.tool_arguments) &&
    previousNode &&
    (v.previous_alias === null || identifier(v.previous_alias))
  );
};
const workspaceSnapshot = (v: unknown): boolean =>
  isRecord(v) &&
  nodePath(v.address) &&
  string(v.alias) &&
  !/^\s*$/u.test(v.alias) &&
  absolutePath(v.project_root) &&
  ['running', 'deleting', 'error'].includes(String(v.status)) &&
  Array.isArray(v.agents) &&
  v.agents.every(agentRegistration);
const resourceItem = (v: unknown): boolean => {
  if (!isRecord(v)) return false;
  const type = String(v.type);
  const toolPathValid =
    type === 'tool'
      ? absolutePath(v.tool_path)
      : type === 'message' || type === 'wrapper'
        ? v.tool_path === null
        : v.tool_path === null || absolutePath(v.tool_path);
  return (
    resourceAddress(v.address) &&
    ['driver', 'tool', 'message', 'wrapper'].includes(type) &&
    resourceSegment(v.scope) &&
    resourceSegment(v.name) &&
    resourceSegment(v.tag) &&
    absolutePath(v.path) &&
    toolPathValid
  );
};
const uiPath = (v: unknown): boolean =>
  string(v) &&
  v.length > 0 &&
  !v.includes('\\') &&
  !v.startsWith('/') &&
  v.split('/').every((part) => part !== '' && part !== '.' && part !== '..');
const agentUiBundle = (v: unknown): boolean =>
  isRecord(v) &&
  string(v.revision) &&
  /^sha256:[0-9a-f]{64}$/.test(v.revision) &&
  v.entry === 'index.html' &&
  Array.isArray(v.files) &&
  v.files.length > 0 &&
  v.files.every(
    (file) =>
      isRecord(file) &&
      uiPath(file.path) &&
      string(file.media_type) &&
      string(file.data) &&
      /^(?:[A-Za-z0-9+/]{4})*(?:[A-Za-z0-9+/]{2}==|[A-Za-z0-9+/]{3}=)?$/.test(file.data),
  ) &&
  v.files.some((file) => isRecord(file) && file.path === 'index.html');
const agentInfo = (v: unknown): boolean =>
  isRecord(v) &&
  target(v) &&
  nodePath(v.workspace) &&
  isRecord(v.creator) &&
  nodePath(v.creator.address) &&
  identifier(v.creator.task_id) &&
  ['starting', 'running', 'closing'].includes(String(v.status)) &&
  errorOrNull(v.error) &&
  Array.isArray(v.tools) &&
  v.tools.every(
    (t) =>
      isRecord(t) &&
      string(t.alias) &&
      absolutePath(t.script_path) &&
      string(t.description) &&
      isRecord(t.input_schema) &&
      nullableString(t.owner_task_id) &&
      'binding' in t,
  ) &&
  Array.isArray(v.sandboxes) &&
  v.sandboxes.every((s) => isRecord(s) && string(s.alias) && string(s.path)) &&
  nullableString(v.sandbox) &&
  (v.model === null ||
    (isRecord(v.model) &&
      string(v.model.id) &&
      string(v.model.model) &&
      string(v.model.provider) &&
      string(v.model.api_type) &&
      integer(v.model.context_window_tokens) &&
      nullableString(v.model.thinking) &&
      nullableString(v.model.reasoning_effort)));
const tasks = (v: unknown): boolean =>
  Array.isArray(v) &&
  v.every(
    (t) =>
      isRecord(t) &&
      string(t.task_id) &&
      string(t.call_id) &&
      string(t.alias) &&
      typeof t.returned === 'boolean' &&
      Array.isArray(t.output) &&
      errorOrNull(t.error),
  );
const historyRecord = (v: unknown): boolean =>
  isRecord(v) &&
  integer(v.sequence) &&
  nullableString(v.turn) &&
  v.kind === 'message' &&
  string(v.content) &&
  integer(v.created_at_ms) &&
  isAgentMessage(v.payload) &&
  v.payload.sequence === v.sequence;
const logRecord = (v: unknown): boolean =>
  isRecord(v) &&
  integer(v.sequence) &&
  integer(v.created_at_ms) &&
  string(v.level) &&
  string(v.source) &&
  string(v.stage) &&
  string(v.message) &&
  'details_json' in v &&
  'context_json' in v &&
  nullableString(v.origin) &&
  nullableString(v.raw_error) &&
  nullableString(v.traceback);
const auditRecord = (v: unknown): boolean =>
  isRecord(v) &&
  integer(v.sequence) &&
  integer(v.created_at_ms) &&
  string(v.source) &&
  nullableString(v.turn) &&
  string(v.content) &&
  'payload' in v;
function images(value: unknown): boolean {
  return (
    value === undefined ||
    (Array.isArray(value) &&
      value.every(
        (image) =>
          isRecord(image) &&
          Object.keys(image).every((key) => key === 'media_type' || key === 'data') &&
          ['image/png', 'image/jpeg', 'image/gif', 'image/webp'].includes(
            String(image.media_type),
          ) &&
          string(image.data) &&
          image.data.length > 0 &&
          image.data.length % 4 === 0 &&
          /^[A-Za-z0-9+/]+={0,2}$/.test(image.data),
      ))
  );
}
const messageBase = (value: Record<string, unknown>, allowed: readonly string[]): boolean => {
  if ('replay' in value || 'images' in value) return false;
  if (value.sequence !== undefined && !positiveInteger(value.sequence)) return false;
  if (value.tag !== undefined && !isRecord(value.tag)) return false;
  if (value.extension !== undefined && !isRecord(value.extension)) return false;
  return Object.keys(value).every((key) => allowed.includes(key));
};
const messageTokenUsage = (v: unknown): boolean => {
  if (!isRecord(v)) return false;
  if (!nonNegativeInt(v.input_tokens) || !nonNegativeInt(v.output_tokens)) return false;
  if (v.cache_hit_tokens !== null && !nonNegativeInt(v.cache_hit_tokens)) return false;
  return Object.keys(v).every((key) =>
    ['input_tokens', 'output_tokens', 'cache_hit_tokens'].includes(key),
  );
};
function nonNegativeInt(value: unknown): boolean {
  return typeof value === 'number' && Number.isSafeInteger(value) && value >= 0;
}
const toolCalls = (value: unknown): boolean =>
  value === undefined ||
  (Array.isArray(value) &&
    value.every(
      (call) =>
        isRecord(call) &&
        Object.keys(call).every((key) => ['id', 'tool_name', 'arguments'].includes(key)) &&
        string(call.id) &&
        string(call.tool_name) &&
        string(call.arguments),
    ));
export function isBasicAgentMessage(value: unknown): value is BasicAgentMessage {
  if (!isRecord(value) || !string(value.type)) return false;
  switch (value.type) {
    case 'system':
      return messageBase(value, ['type', 'content', 'sequence', 'tag', 'extension']) && string(value.content);
    case 'user':
      return (
        messageBase(value, ['type', 'content', 'data', 'sequence', 'tag', 'extension']) &&
        string(value.content) &&
        images(value.data)
      );
    case 'assistant':
      return (
        messageBase(value, [
          'type', 'request_id', 'content', 'reasoning', 'tool_calls', 'usage', 'stop_reason',
          'sequence', 'tag', 'extension',
        ]) &&
        optionalNullableString(value.request_id) &&
        optionalNullableString(value.content) &&
        optionalNullableString(value.reasoning) &&
        toolCalls(value.tool_calls) &&
        (value.usage === undefined || value.usage === null || messageTokenUsage(value.usage)) &&
        (value.stop_reason === undefined ||
          ['completed', 'tool_calls', 'length', 'content_filter'].includes(String(value.stop_reason)))
      );
    case 'tool_call':
      return (
        messageBase(value, ['type', 'data', 'tool_call_id', 'tool_name', 'content', 'failed', 'sequence', 'tag', 'extension']) &&
        string(value.content) &&
        string(value.tool_call_id) &&
        string(value.tool_name) &&
        typeof value.failed === 'boolean' &&
        images(value.data)
      );
    default:
      return false;
  }
}
export function isRequestAgentMessage(value: unknown): value is RequestAgentMessage {
  return isBasicAgentMessage(value) && !('sequence' in value);
}
export function isAgentMessage(value: unknown): value is AgentMessage {
  if (!isRecord(value) || !string(value.type)) return false;
  switch (value.type) {
    case 'system':
    case 'user':
    case 'assistant':
    case 'tool_call':
      return isBasicAgentMessage(value);
    case 'error':
      return (
        messageBase(value, ['type', 'message', 'request_id', 'code', 'details', 'sequence', 'tag', 'extension']) &&
        string(value.message) &&
        optionalNullableString(value.request_id) &&
        (value.code === undefined || string(value.code))
      );
    case 'inject':
      return (
        messageBase(value, ['type', 'messages', 'sequence', 'tag', 'extension']) &&
        Array.isArray(value.messages) &&
        value.messages.every(isBasicAgentMessage)
      );
    case 'tag':
      return (
        messageBase(value, ['type', 'tag', 'sequence', 'extension']) &&
        isRecord(value.tag)
      );
    default:
      return false;
  }
}
const TOKEN_USAGE_FIELDS = [
  'input_tokens',
  'output_tokens',
  'cache_hit_tokens',
  'cache_reported_input_tokens',
  'inference_count',
] as const;
const TOKEN_USAGE_FIELD_SET = new Set<string>(TOKEN_USAGE_FIELDS);
const U64_MAX = 18446744073709551615n;
const I64_MAX = 9223372036854775807n;
const usageCount = (value: unknown): value is bigint =>
  typeof value === 'bigint' && value >= 0n && value <= U64_MAX;
const usageRevision = (value: unknown): value is bigint =>
  typeof value === 'bigint' && value >= 0n && value <= I64_MAX;
function tokenUsage(value: unknown): boolean {
  if (!isRecord(value)) return false;
  return (
    Object.keys(value).length === TOKEN_USAGE_FIELDS.length &&
    TOKEN_USAGE_FIELDS.every((field) => field in value && usageCount(value[field]))
  );
}
function zeroTokenUsage(value: unknown): boolean {
  return isRecord(value) && TOKEN_USAGE_FIELDS.every((field) => value[field] === 0n);
}
function exactKeys(value: Record<string, unknown>, keys: readonly string[]): boolean {
  return Object.keys(value).length === keys.length && keys.every((key) => key in value);
}
function jsonParent(value: unknown): Record<string, unknown> | null {
  return isRecord(value) ? value : null;
}
interface JsonParseContext {
  source?: string;
}
type LosslessReviver = (
  this: unknown,
  key: string,
  value: unknown,
  context?: JsonParseContext,
) => unknown;
const parseJson = JSON.parse as unknown as (text: string, reviver: LosslessReviver) => unknown;
function parseWireJson(raw: string): unknown {
  return parseJson(raw, function (key, value, context) {
    if (typeof value !== 'number') return value;
    const parent = jsonParent(this);
    if (!parent) return value;
    const usageField =
      TOKEN_USAGE_FIELD_SET.has(key) &&
      'cache_reported_input_tokens' in parent &&
      'inference_count' in parent;
    const usageRevisionField =
      key === 'revision' &&
      (parent.type === 'agent.usage.res' || parent.type === 'agent.usage.sync');
    const blockSnapshotId =
      key === 'snapshot_id' && 'upstream_id' in parent && 'file_name' in parent;
    if (!usageField && !usageRevisionField && !blockSnapshotId) return value;
    const source = context?.source;
    if (typeof source === 'string' && /^-?\d+$/.test(source)) return BigInt(source);
    if (Number.isSafeInteger(value)) return BigInt(value);
    return value;
  });
}
const basicMessages = (data: unknown): boolean =>
  Array.isArray(data) && data.every(isBasicAgentMessage);
const trueData = (data: unknown): boolean => data === true;
const objectData = (data: unknown): boolean => isRecord(data);
export const isAgentBlockDocument = (data: unknown): data is AgentBlockDocument =>
  isRecord(data) && exactKeys(data, ['messages', 'revision']) && basicMessages(data.messages) &&
  typeof data.revision === 'string' && /^[0-9a-f]{64}$/.test(data.revision);
export const isAgentConfigDocument = (data: unknown): data is AgentConfigDocument =>
  isRecord(data) &&
  exactKeys(data, ['content', 'revision']) &&
  typeof data.content === 'string' &&
  typeof data.revision === 'string' &&
  /^[0-9a-f]{64}$/.test(data.revision);
const snapshotData = (data: unknown): boolean =>
  isRecord(data) && isRecord(data.timeline) && Array.isArray(data.snapshots) && data.snapshots.every(isRecord);
const turnData = (data: unknown): boolean => identifier(data);
const clientInfo = (v: unknown): boolean =>
  isRecord(v) &&
  exactKeys(v, ['name', 'client_type']) &&
  identifier(v.name) &&
  !/[\\/:]/u.test(String(v.name)) &&
  v.name !== '.' &&
  v.name !== '..' &&
  v.client_type === 'webui';
const exact = (v: Record<string, unknown>, keys: string[]): boolean => exactKeys(v, keys);
export function parseServerMessage(raw: string): ServerMessage | null {
  try {
    const v: unknown = parseWireJson(raw);
    if (!isRecord(v) || !string(v.type)) return null;
    const failure = v.success === false && protocolError(v.error);
    const reply = string(v.id) && (v.success === true ? v.error === undefined : failure);
    const receipt = (): boolean => {
      if (!reply) return false;
      if (v.success === false) return exact(v, ['type', 'id', 'success', 'error']);
      return exact(v, ['type', 'id', 'success']);
    };
    const operation = (check: (data: unknown) => boolean): boolean => {
      if (!reply) return false;
      if (v.success === false) return exact(v, ['type', 'id', 'success', 'error']);
      return exact(v, ['type', 'id', 'success', 'data']) && check(v.data);
    };
    const page = (check: (item: unknown) => boolean): boolean => {
      if (!reply || !target(v)) return false;
      if (v.success === false) return exact(v, ['type', 'id', 'success', 'address', 'error']);
      return (
        exact(v, [
          'type', 'id', 'success', 'address', 'records', 'next_before_sequence', 'next_after_sequence',
        ]) &&
        Array.isArray(v.records) &&
        v.records.every(check) &&
        (v.next_before_sequence === null || integer(v.next_before_sequence)) &&
        (v.next_after_sequence === null || integer(v.next_after_sequence))
      );
    };
    let valid = false;
    switch (v.type) {
      case 'connection.register.result':
        if (!reply) break;
        if (v.success === false)
          valid = exact(v, ['type', 'id', 'success', 'error']);
        else valid = exact(v, ['type', 'id', 'success', 'client']) && clientInfo(v.client);
        break;
      case 'resource.res':
        if (!reply) break;
        if (v.success === false)
          valid = exact(v, ['type', 'id', 'success', 'error']);
        else
          valid =
            exact(v, ['type', 'id', 'success', 'resources']) &&
            Array.isArray(v.resources) &&
            v.resources.every(resourceItem);
        break;
      case 'workspace.res':
        if (!reply) break;
        if (v.success === false)
          valid = exact(v, ['type', 'id', 'success', 'error']);
        else
          valid =
            exact(v, ['type', 'id', 'success', 'workspaces']) &&
            Array.isArray(v.workspaces) &&
            v.workspaces.every(workspaceSnapshot);
        break;
      case 'workspace.sync':
        valid =
          exact(v, ['type', 'workspaces']) &&
          Array.isArray(v.workspaces) &&
          v.workspaces.every(workspaceSnapshot);
        break;
      case 'agent.res':
        if (!reply) break;
        if (v.success === false)
          valid = exact(v, ['type', 'id', 'success', 'error']);
        else
          valid =
            exact(v, ['type', 'id', 'success', 'agents']) &&
            Array.isArray(v.agents) &&
            v.agents.every(agentInfo);
        break;
      case 'agent.sync':
        valid =
          exact(v, ['type', 'agents']) &&
          Array.isArray(v.agents) &&
          v.agents.every(agentInfo);
        break;
      case 'workspace.create.result':
      case 'workspace.delete.result':
      case 'workspace.rename.result':
      case 'agent.rename.result':
      case 'agent.start.result':
      case 'agent.stop.result':
      case 'agent.archive.result':
      case 'agent.turn.abort.result':
        valid = receipt();
        break;
      case 'agent.ui.res':
        if (!reply || !target(v)) break;
        if (v.success === false)
          valid = exact(v, ['type', 'id', 'address', 'success', 'error']);
        else
          valid =
            exact(v, ['type', 'id', 'address', 'success', 'ui']) &&
            (v.ui === null || agentUiBundle(v.ui));
        break;
      case 'agent.ui.sync':
        valid =
          exact(v, ['type', 'address', 'ui', 'error']) &&
          target(v) &&
          (v.ui === null || agentUiBundle(v.ui)) &&
          errorOrNull(v.error) &&
          (v.error === null || v.ui === null);
        break;
      case 'agent.turn.res':
        if (!reply) break;
        if (v.success === false)
          valid = exact(v, ['type', 'id', 'success', 'error']);
        else
          valid =
            exact(v, ['type', 'id', 'success', 'state']) &&
            isRecord(v.state) &&
            exact(v.state, ['address', 'turn']) &&
            target(v.state) &&
            nullableString(v.state.turn);
        break;
      case 'agent.turn.sync':
        valid =
          exact(v, ['type', 'address', 'turn']) &&
          target(v) &&
          nullableString(v.turn);
        break;
      case 'agent.task.res':
        if (!reply || !target(v)) break;
        if (v.success === false)
          valid = exact(v, ['type', 'id', 'success', 'address', 'error']);
        else
          valid =
            exact(v, ['type', 'id', 'success', 'address', 'tasks']) && tasks(v.tasks);
        break;
      case 'agent.task.sync':
        valid =
          exact(v, ['type', 'address', 'tasks']) && target(v) && tasks(v.tasks);
        break;
      case 'agent.usage.res':
        if (!reply || !target(v)) break;
        if (v.success === false) {
          valid = exactKeys(v, ['type', 'id', 'success', 'address', 'error']);
        } else {
          valid =
            exactKeys(v, ['type', 'id', 'success', 'address', 'revision', 'usage']) &&
            usageRevision(v.revision) &&
            tokenUsage(v.usage) &&
            (v.revision !== 0n || zeroTokenUsage(v.usage));
        }
        break;
      case 'agent.usage.sync':
        valid =
          exactKeys(v, ['type', 'address', 'revision', 'usage']) &&
          target(v) &&
          usageRevision(v.revision) &&
          tokenUsage(v.usage) &&
          (v.revision !== 0n || zeroTokenUsage(v.usage));
        break;
      case 'agent.history.res':
        valid = page(historyRecord);
        break;
      case 'agent.log.res':
        valid = page(logRecord);
        break;
      case 'agent.mcl.res':
        valid = page(auditRecord);
        break;
      case 'agent.log.sync':
        valid =
          exact(v, ['type', 'address', 'records']) &&
          target(v) &&
          Array.isArray(v.records) &&
          v.records.every(logRecord);
        break;
      case 'agent.mcl.sync':
        valid =
          exact(v, ['type', 'address', 'records']) &&
          target(v) &&
          Array.isArray(v.records) &&
          v.records.every(auditRecord);
        break;
      case 'agent.message.send.result':
        valid = operation(trueData);
        break;
      case 'agent.evaluate.result':
        valid = operation(basicMessages);
        break;
      case 'agent.config.get.result':
        valid = operation(objectData);
        break;
      case 'agent.config.read.result':
        valid = operation(isAgentConfigDocument);
        break;
      case 'agent.block.read.result':
        valid = operation(isAgentBlockDocument);
        break;
      case 'agent.block.edit.result':
      case 'agent.config.update.result':
      case 'agent.wrapper.set.result':
      case 'agent.config.set.result':
      case 'agent.config.delete.result':
      case 'agent.model.set.result':
      case 'agent.block.create.result':
      case 'agent.block.set.result':
      case 'agent.block.append.result':
      case 'agent.block.snapshot.result':
      case 'agent.block.restore.result':
      case 'agent.turn.finish.result':
      case 'agent.wake.result':
      case 'agent.tool.import.result':
        valid = operation(trueData);
        break;
      case 'agent.block.snapshots.result':
        valid = operation(snapshotData);
        break;
      case 'agent.turn.start.result':
        valid = operation(turnData);
        break;
      case 'agent.tool.call.result':
        valid = operation(basicMessages);
        break;
      case 'agent.message.chunk.sync':
        valid =
          exact(v, ['type', 'address', 'turn', 'tag', 'generation', 'sequence', 'content', 'reasoning']) &&
          target(v) &&
          nullableString(v.turn) &&
          (v.tag === null || isRecord(v.tag)) &&
          string(v.generation) &&
          positiveInteger(v.sequence) &&
          string(v.content) &&
          string(v.reasoning) &&
          (v.content.length > 0 || v.reasoning.length > 0);
        break;
      case 'agent.message.full.sync':
        valid =
          exact(v, ['type', 'address', 'turn', 'tag', 'generation', 'history_sequence', 'message', 'error']) &&
          target(v) &&
          nullableString(v.turn) &&
          (v.tag === null || isRecord(v.tag)) &&
          nullableString(v.generation) &&
          (v.history_sequence === null || integer(v.history_sequence)) &&
          isAgentMessage(v.message) &&
          errorOrNull(v.error) &&
          !(v.generation === null && v.tag !== null) &&
          !(v.history_sequence !== null && (v.generation !== null || v.tag !== null)) &&
          (v.history_sequence === null || v.message.sequence === v.history_sequence);
        break;
      case 'model.config.res':
        if (!reply) break;
        if (v.success === false)
          valid = exact(v, ['type', 'id', 'success', 'error']);
        else valid = exact(v, ['type', 'id', 'success', 'content']) && string(v.content);
        break;
      case 'model.config.sync':
        valid =
          exact(v, ['type', 'content', 'error']) &&
          nullableString(v.content) &&
          errorOrNull(v.error) &&
          !(typeof v.content === 'string' && v.error !== null) &&
          !(isRecord(v.error) && v.content !== null);
        break;
      case 'model.config.update.result':
        valid = receipt();
        break;
    }
    return valid ? (v as unknown as ServerMessage) : null;
  } catch {
    return null;
  }
}
