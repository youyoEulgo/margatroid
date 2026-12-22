/* eslint-disable @typescript-eslint/ban-ts-comment */
// @ts-nocheck
/// <reference types="node" />
import { strict as assert } from 'node:assert';
import { test } from 'node:test';
import { createPinia, setActivePinia } from 'pinia';
import { createRenderer, h, markRaw, nextTick } from 'vue';
import SidebarTree from '../components/SidebarTree.vue';
import { workspaceFileUrl } from '../lib/workspaceUrl';
import {
  parseModelConfig,
  parseModelRoutes,
  serializeModelConfig,
  thinkingOptions,
  effortOptions,
  validateModelRoute,
} from '../lib/modelConfig';
import {
  buildWorkspaceSidebar,
  historyEntries,
  latestContextTokens,
  useWorkbenchStore,
} from './workbench';
import {
  isAgentMessage,
  isBasicAgentMessage,
  isRequestAgentMessage,
  parseServerMessage,
  type AgentHistory,
  type AgentInfo,
  type AgentState,
  type WorkspaceSnapshot,
} from '../types/protocol';
import { formatToolPayload } from '../lib/format';
import { groupProcessEntries } from '../lib/processGroups';
import { cacheHitRate, compactTokenNumber, usageMetrics } from '../lib/usage';
import { buildDriverDocument } from '../lib/driverUi';
import {
  validateImageBudget,
  wireImages,
  metadataText,
  imageMediaType,
  importImage,
} from '../lib/images';

const workspace = '/demo';
const address = '/demo/assistant';
const ws: WorkspaceSnapshot = {
  address: workspace,
  alias: 'Demo',
  project_root: '/project',
  status: 'running',
  agents: [
    {
      id: 'agent-1',
      parent_node: workspace,
      node_name: 'assistant',
      alias: 'Assistant',
      category: 'normal',
      tool_path: '/tools/assistant/main.lua',
      tool_arguments: { node_name: 'assistant' },
      previous_node_name: null,
      previous_alias: null,
    },
  ],
};
const agent: AgentInfo = {
  address,
  workspace,
  creator: { address: workspace, task_id: 'task:driver-1' },
  status: 'running',
  tools: [
    {
      alias: 'read_file',
      script_path: '/tools/read_file/main.lua',
      description: 'Read a file',
      input_schema: { type: 'object' },
      owner_task_id: null,
      binding: null,
    },
  ],
  sandboxes: [
    { alias: 'workspace_write', path: '/sandboxes/workspace-write/main.sh' },
    { alias: 'read_only', path: '/sandboxes/read-only/main.sh' },
  ],
  sandbox: 'workspace_write',
  model: {
    id: 'default/model',
    model: 'model-name',
    provider: 'openai',
    api_type: 'chat_completions',
    context_window_tokens: 131072,
    thinking: null,
    reasoning_effort: null,
  },
  error: null,
};
interface Wire {
  type: string;
  id: string;
  message: Record<string, unknown>;
}

function setup(workspaces: WorkspaceSnapshot[] = [ws], agents: AgentInfo[] = [agent]) {
  setActivePinia(createPinia());
  const store = useWorkbenchStore();
  const original = globalThis.WebSocket;
  const sent: Wire[] = [];
  const sockets: Socket[] = [];
  class Socket {
    static OPEN = 1;
    readyState = 1;
    onopen: (() => void) | null = null;
    onclose: (() => void) | null = null;
    onmessage: ((event: { data: string }) => void) | null = null;
    onerror: (() => void) | null = null;
    constructor() {
      sockets.push(this);
    }
    close() {}
    send(raw: string) {
      sent.push(JSON.parse(raw));
    }
  }
  globalThis.WebSocket = Socket as unknown as typeof WebSocket;
  const receive = (event: unknown) =>
    sockets.at(-1)!.onmessage?.({ data: JSON.stringify(event) });
  const receiveRaw = (data: string) => sockets.at(-1)!.onmessage?.({ data });
  store.connect();
  sockets[0]!.onopen?.();
  receive({
    type: 'connection.register.result',
    id: sent[0]!.id,
    success: true,
    client: { name: 'webui-test', client_type: 'webui' },
  });
  receive({
    type: 'workspace.res',
    id: sent.find((x) => x.type === 'workspace.req')!.id,
    success: true,
    workspaces,
  });
  receive({
    type: 'agent.res',
    id: sent.find((x) => x.type === 'agent.req')!.id,
    success: true,
    agents,
  });
  const reply = (event: unknown) => receive(event);
  const tick = () => new Promise<void>((resolve) => setImmediate(resolve));
  return { store, sent, sockets, receive, receiveRaw, reply, tick, cleanup() {
    store.disconnect();
    globalThis.WebSocket = original;
  } };
}

function usageSnapshot(input = 150, output = 30, hit = 40, reported = 100, inferences = 3) {
  return {
    input_tokens: input,
    output_tokens: output,
    cache_hit_tokens: hit,
    cache_reported_input_tokens: reported,
    inference_count: inferences,
  };
}

function historyRecord(sequence: number, content = 'answer') {
  return {
    sequence,
    turn: null,
    kind: 'message',
    content,
    payload: {
      type: 'assistant',
      sequence,
      content,
      reasoning: null,
      tool_calls: [],
      stop_reason: 'completed',
    },
    created_at_ms: 1000 + sequence,
  };
}
function history(messages: AgentHistory['messages']): AgentHistory {
  return {
    workspace: { id: workspace, name: 'Demo', project_root: '/project' },
    agent: address,
    messages,
  };
}
function page(id: string, records: unknown[] = [], before: number | null = null, after: number | null = null) {
  return {
    type: 'agent.history.res',
    id,
    success: true,
    address,
    records,
    next_before_sequence: before,
    next_after_sequence: after,
  };
}
function chunk(
  sequence = 1,
  content = 'part',
  reasoning = '',
  generation = 'generation-1',
  tag: unknown = null,
) {
  return {
    type: 'agent.message.chunk.sync',
    address,
    turn: 'turn-1',
    generation,
    sequence,
    content,
    reasoning,
    tag,
  };
}
function full(
  sequence: number | null = null,
  generation: string | null = 'generation-1',
  content = 'complete',
  tag: unknown = null,
  messageOverride?: Record<string, unknown>,
) {
  const message = messageOverride ?? {
    type: 'assistant',
    ...(sequence === null ? {} : { sequence }),
    ...(generation ? { request_id: generation } : {}),
    content,
    reasoning: 'thought',
    tool_calls: [],
    stop_reason: 'completed',
  };
  return {
    type: 'agent.message.full.sync',
    address,
    turn: 'turn-1',
    generation,
    history_sequence: sequence,
    message,
    error: null,
    tag,
  };
}
function operationResult(id: string, data: unknown = true) {
  return { success: true, data, id };
}

/* ------------------------------------------------------------------ */
/* Pure helpers                                                        */
/* ------------------------------------------------------------------ */

test('removing the last route keeps models at the root alongside extra tables', () => {
  const routes = parseModelConfig('label = "demo"\n[extra]\nkey = "value"\n[[models]]\nid = "one"\n');
  routes.splice(0);
  const text = serializeModelConfig(routes);
  assert.match(text, /^models = \[\]/);
  assert.match(text, /label = "demo"/);
  assert.match(text, /\[extra\]\nkey = "value"/);
});

test('model config form round-trips nested provider config and preserves extras', () => {
  const source = `# comment preserved only in raw mode
[[models]]
id = 'deepseek-chat'
model = 'deepseek-chat-test'
provider = 'deepseek'
api_type = 'chat_completions'
base_url = 'https://api.deepseek.com/v1'
api_key = 'secret'
context_window = '128k'
thinking = 'enabled'
reasoning_effort = 'high'

[[models]]
id = 'azure-demo'
model = 'deployment-model'
provider = 'azure'
api_type = 'responses'
base_url = 'https://example.openai.azure.com/openai/v1'
api_key = 'EXAMPLE'
context_window = '256k'
[models.provider_config]
deployment = 'my-deployment'
api_version = 'v1'
auth_mode = 'api_key'
developer_role = false

[[models]]
id = 'google-demo'
model = 'gemini-2.5-pro'
provider = 'google'
api_type = 'generate_content'
base_url = 'https://generativelanguage.googleapis.com/v1beta'
api_key = 'EXAMPLE'
context_window = '1m'
[models.provider_config.capabilities]
images = true
thinking_budget = true
[models.provider_config.thinking]
include_thoughts = true
budget_tokens = -1

[[models]]
id = 'mistral-demo'
model = 'mistral-example'
provider = 'mistral'
api_type = 'chat_completions'
base_url = 'https://api.mistral.ai'
api_key = 'EXAMPLE'
context_window = '128k'
[models.provider_config]
reasoning_effort = 'medium'
tool_choice = { type = "function", function = { name = "read_file" } }
`;
  const routes = parseModelConfig(source);
  assert.equal(routes.length, 4);
  assert.equal(routes[0]?.id, 'deepseek-chat');
  assert.equal(validateModelRoute(routes[0]!), null);
  assert.equal(routes[1]?.providerConfig?.deployment, 'my-deployment');
  assert.equal(routes[1]?.providerConfig?.developer_role, false);
  assert.equal(validateModelRoute(routes[1]!), null);
  assert.equal(routes[2]?.providerConfig?.thinking?.budget_tokens, -1);
  assert.equal(validateModelRoute(routes[2]!), null);
  assert.equal(routes[3]?.providerConfig?.tool_choice?.function?.name, 'read_file');
  assert.equal(validateModelRoute(routes[3]!), null);
  const roundTrip = serializeModelConfig(routes);
  const reparsed = parseModelConfig(roundTrip);
  assert.deepEqual(reparsed, routes);
  assert.equal(serializeModelConfig([]), 'models = []\n');
  assert.equal(validateModelRoute({ ...routes[0]!, provider: 'openai', apiType: 'messages' }),
    'openai does not support messages.');
  assert.equal(
    validateModelRoute({ ...routes[0]!, contextWindow: '128' }),
    'Context window must be an integer followed by k, m, b or t.',
  );
  assert.equal(
    validateModelRoute({
      ...routes[0]!,
      provider: 'openai',
      apiType: 'chat_completions',
      thinking: '',
      reasoningEffort: 'max',
    }),
    'Reasoning effort max is not supported for this provider/API.',
  );
});

test('model config keeps omitted defaults, explicit empties and multiline values', () => {
  const source = `[[models]]
id = 'bedrock-empty'
model = 'm'
provider = 'bedrock'
api_type = 'converse'
base_url = 'https://example.com'
api_key = ''
note = """
first # line
second "quoted" line
"""
[models.provider_config]
region = 'us-east-1'
[models.provider_config.auth]
type = 'sig_v4'
access_key_id = 'AK'
secret_access_key = 'SK'
`;
  const routes = parseModelConfig(source);
  const route = routes[0]!;
  assert.equal(route.contextWindow, '');
  assert.equal(route.apiKey, '');
  assert.ok(route.emptyFields?.includes('api_key'));
  assert.equal(route.extra.note, 'first # line\nsecond "quoted" line\n');
  assert.equal(validateModelRoute(route), null);
  const reparsed = parseModelConfig(serializeModelConfig(routes));
  assert.deepEqual(reparsed, routes);
  assert.ok(!serializeModelConfig(routes).includes('context_window'));
  assert.ok(serializeModelConfig(routes).includes('api_key = ""'));
});

test('model config validates provider branches and capability constraints', () => {
  const base = parseModelConfig(`[[models]]
id = 'r'
model = 'm'
provider = 'openai'
api_type = 'responses'
base_url = 'https://api.example.com/v1'
api_key = 'key'
context_window = '1m'
`)[0]!;
  assert.ok(validateModelRoute(base) === null);
  assert.match(
    validateModelRoute({ ...base, providerConfig: {} }),
    /provider_config must be omitted/,
  );
  assert.match(
    validateModelRoute({
      ...base,
      provider: 'anthropic',
      apiType: 'messages',
      thinking: 'enabled',
      reasoningEffort: 'high',
    }),
    /adaptive/,
  );
  assert.match(
    validateModelRoute({ ...base, thinking: 'disabled', reasoningEffort: 'high' }),
    /conflicts/,
  );
  assert.match(
    validateModelRoute({ ...base, provider: 'deepseek', apiType: 'chat_completions', thinking: 'enabled', reasoningEffort: '' }),
    /requires reasoning effort/,
  );
  const azure = {
    ...base,
    provider: 'azure',
    apiType: 'responses',
    providerConfig: {
      deployment: 'dep',
      api_version: 'v1',
      auth_mode: 'api_key',
    },
  };
  assert.equal(validateModelRoute(azure), null);
  assert.equal(validateModelRoute({ ...azure, reasoningEffort: 'max' }), null);
  assert.match(
    validateModelRoute({ ...azure, providerConfig: { ...azure.providerConfig, deployment: '' } }),
    /deployment is required/,
  );
  const google = {
    ...base,
    provider: 'google',
    apiType: 'generate_content',
    providerConfig: {
      capabilities: { thinking_budget: true, strict_tools: true },
      thinking: { budget_tokens: 1024 },
      tool_choice: 'VALIDATED',
    },
  };
  assert.equal(validateModelRoute(google), null);
  assert.match(
    validateModelRoute({
      ...google,
      providerConfig: {
        capabilities: { thinking_level: true, thinking_budget: true },
        thinking: { level: 'HIGH', budget_tokens: 1 },
      },
    }),
    /not both/,
  );
  assert.match(
    validateModelRoute({
      ...google,
      providerConfig: { tool_choice: 'VALIDATED' },
    }),
    /strict_tools/,
  );
  const vertex = {
    ...base,
    provider: 'vertex',
    apiType: 'generate_content',
    providerConfig: {
      auth: 'access_token',
      endpoint_scope: 'project',
      project: 'project-1',
      location: 'us-central1',
    },
  };
  assert.equal(validateModelRoute(vertex), null);
  assert.match(
    validateModelRoute({
      ...vertex,
      providerConfig: { ...vertex.providerConfig, endpoint_scope: 'collection' },
    }),
    /must be omitted/,
  );
  const bedrock = {
    ...base,
    provider: 'bedrock',
    apiType: 'converse',
    apiKey: '',
    providerConfig: {
      region: 'us-east-1',
      auth: { type: 'sig_v4', access_key_id: 'AK', secret_access_key: 'SK' },
    },
  };
  assert.equal(validateModelRoute(bedrock), null);
  assert.match(validateModelRoute({ ...bedrock, apiKey: 'not-empty' }), /Bedrock/);
  const mistral = {
    ...base,
    provider: 'mistral',
    apiType: 'chat_completions',
    providerConfig: { prompt_mode: 'reasoning' },
  };
  assert.equal(validateModelRoute(mistral), null);
  assert.match(
    validateModelRoute({ ...mistral, thinking: 'enabled' }),
    /top-level thinking/,
  );
  const pi = {
    ...base,
    provider: 'pi',
    apiType: 'pi_messages',
    providerConfig: { reasoning: 'medium' },
  };
  assert.equal(validateModelRoute(pi), null);
  assert.match(
    validateModelRoute({ ...pi, reasoningEffort: 'high' }),
    /top-level reasoning_effort/,
  );
  assert.ok(thinkingOptions(mistral).includes('reasoning'));
  assert.ok(effortOptions({ ...azure, reasoningEffort: '' }).includes('max'));
});

test('model config routes expose ids without assuming the upstream model name', () => {
  const routes = parseModelRoutes(
    `[[models]]\nid = 'deepseek-v4.1-flash'\nmodel = 'deepseek-v4.1-flash-test'\nprovider = 'deepseek'\n\n[[models]]\nid = 'other/route'\nmodel = 'internal-route'\n`,
  );
  assert.deepEqual(routes.map((route) => route.id), ['deepseek-v4.1-flash', 'other/route']);
  assert.deepEqual(routes.map((route) => route.model), ['deepseek-v4.1-flash-test', 'internal-route']);
});

test('Workspace Markdown resources map to the encoded HTTP file route', () => {
  const context = { workspace: '/demo', endpoint: 'ws://127.0.0.1:3939/ws' };
  assert.equal(
    workspaceFileUrl('./mikuji.png', context),
    'http://127.0.0.1:3939/%2Fdemo/mikuji.png',
  );
  assert.equal(
    workspaceFileUrl('../mikuji.png', { ...context, baseDir: 'docs' }),
    'http://127.0.0.1:3939/%2Fdemo/mikuji.png',
  );
  assert.equal(
    workspaceFileUrl('a b/%E4%B8%AD.png', context),
    'http://127.0.0.1:3939/%2Fdemo/a%20b/%25E4%25B8%25AD.png',
  );
  assert.equal(workspaceFileUrl('https://example.test/a.png', context), undefined);
  assert.equal(workspaceFileUrl('data:image/png;base64,AA==', context), undefined);
  assert.equal(workspaceFileUrl('/absolute.png', context), undefined);
  assert.equal(workspaceFileUrl('../../escape.png', context), undefined);
  assert.equal(workspaceFileUrl('./mikuji.png', { workspace: context.workspace }), undefined);
});

test('Driver UI documents inline entry assets and inject the selected agent', () => {
  const document = buildDriverDocument(
    {
      revision: `sha256:${'c'.repeat(64)}`,
      entry: 'index.html',
      files: [
        {
          path: 'index.html',
          media_type: 'text/html; charset=utf-8',
          data: Buffer.from(
            '<html><head><link rel="stylesheet" href="app.css"><script src="app.js"></script></head><body></body></html>',
          ).toString('base64'),
        },
        {
          path: 'app.css',
          media_type: 'text/css; charset=utf-8',
          data: Buffer.from('body{color:red}').toString('base64'),
        },
        {
          path: 'app.js',
          media_type: 'text/javascript; charset=utf-8',
          data: Buffer.from('window.loaded = true').toString('base64'),
        },
      ],
    },
    { endpoint: 'ws://127.0.0.1:3939/ws', address },
  );
  assert.ok(document.includes('<style>body{color:red}</style>'));
  assert.ok(document.includes('window.loaded = true'));
  assert.ok(document.includes('__MARGATROID_DRIVER__'));
  assert.ok(document.includes(address));
  assert.ok(!document.includes('src="app.js"'));
});

test('history helper renders data and usage without exposing metadata as text', () => {
  const entry: AgentHistory = history([
    {
      sequence: 7,
      turn: null,
      kind: 'message',
      content: '',
      payload: {
        type: 'assistant',
        sequence: 7,
        content: 'answer',
        reasoning: 'thought',
        usage: { input_tokens: 100, output_tokens: 10, cache_hit_tokens: null },
        tool_calls: [],
      },
      created_at_ms: 10,
    },
  ]);
  assert.equal(historyEntries(entry)[0]?.content, 'answer');
  assert.equal(historyEntries(entry)[0]?.thinking, 'thought');
  assert.equal(latestContextTokens(entry), 110);
});

test('history keeps unknown records and background task identifiers as plain text and metadata', () => {
  const entry = historyEntries(
    history([
      {
        sequence: 90,
        turn: null,
        kind: 'mcl',
        content: 'Background task: task-42',
        payload: { task_id: 'task-42', completed: false },
        created_at_ms: 123,
      },
    ]),
  )[0]!;
  assert.equal(entry.role, 'record');
  assert.match(entry.content, /task-42/);
  assert.match(metadataText(entry.payload), /task-42/);
});

test('images keep wire-only metadata and reject unsupported formats or excessive budgets', async () => {
  const image = { media_type: 'image/png', data: 'iVBORw0KGgo=', name: 'private.png', size: 8 };
  assert.deepEqual(wireImages([image]), [{ media_type: image.media_type, data: image.data }]);
  assert.ok(!metadataText({ data: [image] }).includes(image.data));
  assert.equal(imageMediaType(new Uint8Array([137, 80, 78, 71, 13, 10, 26, 10])), 'image/png');
  assert.equal(imageMediaType(new TextEncoder().encode('<svg/>')), null);
  validateImageBudget(Array(8).fill(2 * 1024 * 1024));
  assert.throws(() => validateImageBudget(Array(9).fill(1)), /8 images/);
  await assert.rejects(
    importImage(new File(['<svg/>'], 'fake.png', { type: 'image/png' })),
    /PNG, JPEG, GIF or WebP/,
  );
  assert.equal(isAgentMessage({ type: 'user', content: '', data: [{ media_type: 'image/svg+xml', data: 'abcd' }] }), false);
});

test('media and tool formatting retain structured data', () => {
  const image = { media_type: 'image/png', data: 'YWJj', local: 'not wire' };
  assert.deepEqual(wireImages([image]), [{ media_type: image.media_type, data: image.data }]);
  assert.throws(() => validateImageBudget(Array(9).fill(1)), /8/);
  assert.ok(formatToolPayload({ hello: 'world' }).includes('hello'));
});

/* ------------------------------------------------------------------ */
/* Protocol parsing                                                    */
/* ------------------------------------------------------------------ */

test('agent message parser separates basic messages from display records', () => {
  assert.equal(isAgentMessage({ type: 'assistant', content: 'ok' }), true);
  assert.equal(isAgentMessage({ type: 'compact', content: 'old' }), false);
  assert.equal(isAgentMessage({ type: 'tag', tag: { token: 'g' } }), true);
  assert.equal(isAgentMessage({ type: 'tag', tag: null }), false);
  assert.equal(isAgentMessage({ type: 'inject', messages: [{ type: 'user', content: 'x' }] }), true);
  assert.equal(
    isAgentMessage({ type: 'inject', messages: [{ type: 'tag', tag: {} }] }),
    false,
  );
  assert.equal(isBasicAgentMessage({ type: 'tag', tag: {} }), false);
  assert.equal(isRequestAgentMessage({ type: 'user', content: 'x' }), true);
  assert.equal(isRequestAgentMessage({ type: 'user', sequence: 1, content: 'x' }), false);
  for (const bad of [
    { type: 'assistant', content: 'bad', replay: null },
    { type: 'user', content: 'bad', images: [] },
    { type: 'assistant', content: 'bad', stop_reason: null },
    { type: 'assistant', content: 'bad', tool_calls: [{ id: 'c', tool_name: 't', arguments: {} }] },
  ])
    assert.equal(isAgentMessage(bad), false);
});

test('server parser enforces strict operation result data and tag rules', () => {
  const base = {
    id: 'op-1',
    success: true,
  };
  assert.ok(parseServerMessage(JSON.stringify({ type: 'agent.message.send.result', ...base, data: true })));
  assert.equal(parseServerMessage(JSON.stringify({ type: 'agent.message.send.result', ...base, data: false })), null);
  assert.equal(parseServerMessage(JSON.stringify({ type: 'agent.message.send.result', ...base })), null);
  assert.equal(parseServerMessage(JSON.stringify({ type: 'agent.message.send.result', ...base, data: true, unknown_field: true })), null);
  assert.ok(parseServerMessage(JSON.stringify({ type: 'agent.evaluate.result', ...base, data: [{ type: 'user', content: 'hi' }] })));
  assert.equal(parseServerMessage(JSON.stringify({ type: 'agent.evaluate.result', ...base, data: [{ type: 'tag', tag: {} }] })), null);
  assert.equal(parseServerMessage(JSON.stringify({ type: 'agent.evaluate.result', ...base, data: false })), null);
  assert.ok(parseServerMessage(JSON.stringify({ type: 'agent.config.get.result', ...base, data: { key: false } })));
  assert.equal(parseServerMessage(JSON.stringify({ type: 'agent.config.get.result', ...base, data: false })), null);
  assert.ok(parseServerMessage(JSON.stringify({ type: 'agent.block.snapshots.result', ...base, data: { timeline: {}, snapshots: [] } })));
  assert.equal(parseServerMessage(JSON.stringify({ type: 'agent.block.snapshots.result', ...base, data: false })), null);
  assert.ok(parseServerMessage(JSON.stringify({ type: 'agent.turn.start.result', ...base, data: 'turn-1' })));
  assert.equal(parseServerMessage(JSON.stringify({ type: 'agent.turn.start.result', ...base, data: false })), null);
  assert.ok(parseServerMessage(JSON.stringify({ type: 'agent.tool.call.result', ...base, data: [] })));
  assert.equal(parseServerMessage(JSON.stringify({ type: 'agent.tool.call.result', ...base, data: [{ type: 'error', message: 'x' }] })), null);
  assert.equal(parseServerMessage(JSON.stringify({ type: 'mcl.execute.result', ...base, data: true })), null);
});

test('server parser requires chunk/full tags and consistent persistence sequences', () => {
  const baseChunk = chunk();
  assert.ok(parseServerMessage(JSON.stringify(baseChunk)));
  assert.equal(parseServerMessage(JSON.stringify({ ...baseChunk, tag: undefined })), null);
  assert.equal(parseServerMessage(JSON.stringify({ ...baseChunk, tag: 'legacy' })), null);
  assert.equal(parseServerMessage(JSON.stringify({ ...baseChunk, content: '', reasoning: '' })), null);
  assert.equal(parseServerMessage(JSON.stringify({ ...baseChunk, sequence: 0 })), null);
  assert.ok(parseServerMessage(JSON.stringify({ ...baseChunk, tag: { token: 'g' } })));
  const generated = full(null, 'generation-1', 'done', { token: 'g' });
  assert.ok(parseServerMessage(JSON.stringify(generated)));
  assert.equal(parseServerMessage(JSON.stringify({ ...generated, generation: null, tag: { token: 'g' } })), null);
  const persisted = { ...full(5, null, 'done', null, { type: 'assistant', sequence: 5, content: 'done', tool_calls: [], stop_reason: 'completed' }) };
  assert.ok(parseServerMessage(JSON.stringify(persisted)));
  assert.equal(parseServerMessage(JSON.stringify({ ...persisted, history_sequence: 4 })), null);
  assert.equal(parseServerMessage(JSON.stringify({ ...persisted, tag: {} })), null);
});

test('usage messages keep u64 counts and i64 revisions lossless', () => {
  const raw =
    '{"type":"agent.usage.res","id":"usage-001","success":true,"address":"/demo/coder","revision":9223372036854775807,"usage":{"input_tokens":18446744073709551615,"output_tokens":18446744073709551614,"cache_hit_tokens":9223372036854775808,"cache_reported_input_tokens":18446744073709551615,"inference_count":4294967296}}';
  const parsed = parseServerMessage(raw);
  assert.ok(parsed);
  assert.equal(parsed.revision, 9223372036854775807n);
  assert.equal(parsed.usage.input_tokens, 18446744073709551615n);
  assert.equal(parsed.usage.cache_hit_tokens, 9223372036854775808n);
  assert.equal(parsed.usage.inference_count, 4294967296n);
  const sync = parseServerMessage(
    '{"type":"agent.usage.sync","address":"/demo/coder","revision":0,"usage":{"input_tokens":0,"output_tokens":0,"cache_hit_tokens":0,"cache_reported_input_tokens":0,"inference_count":0}}',
  );
  assert.ok(sync);
  assert.equal(sync.revision, 0n);
});

test('agent usage parser enforces snapshot shape, bounds and zero revision rule', () => {
  const usage = usageSnapshot();
  assert.ok(parseServerMessage(JSON.stringify({ type: 'agent.usage.res', id: 'u1', success: true, address, revision: 9, usage })));
  assert.ok(parseServerMessage(JSON.stringify({ type: 'agent.usage.sync', address, revision: 9, usage })));
  for (const bad of [
    { type: 'agent.usage.res', id: 'u1', success: true, address, revision: 9 },
    { type: 'agent.usage.res', id: 'u1', success: true, address, usage },
    { type: 'agent.usage.res', id: 'u1', success: false, address, error: { code: 'X', message: 'x' }, usage: null },
    { type: 'agent.usage.res', id: 'u1', success: false, address, error: { code: 'X', message: 'x' }, revision: 0 },
    { type: 'agent.usage.res', id: 'u1', success: true, address, revision: 9, usage, error: { code: 'X', message: 'x' } },
    { type: 'agent.usage.sync', address, revision: 9, usage, id: 'u1' },
    { type: 'agent.usage.sync', address, revision: 0, usage },
    { type: 'agent.usage.sync', address, revision: 9, usage: { ...usage, input_tokens: -1 } },
    { type: 'agent.usage.sync', address, revision: 9, usage: { ...usage, input_tokens: null } },
    { type: 'agent.usage.sync', address, revision: 9, usage: { ...usage, extra: 1 } },
    { type: 'agent.usage.sync', address, revision: 9223372036854775808, usage },
  ])
    assert.equal(parseServerMessage(JSON.stringify(bad)), null);
});

test('resource and connection parsing use new resource types and client identity', () => {
  const resource = {
    address: 'message:margatroid/coder:dev',
    type: 'message',
    scope: 'margatroid',
    name: 'coder',
    tag: 'dev',
    path: '/messages/margatroid/coder/dev/message.toml',
    tool_path: null,
  };
  assert.ok(parseServerMessage(JSON.stringify({ type: 'resource.res', id: 'r', success: true, resources: [resource] })));
  assert.equal(parseServerMessage(JSON.stringify({ type: 'resource.res', id: 'r', success: true, resources: [{ ...resource, type: 'prompt' }] })), null);
  assert.equal(parseServerMessage(JSON.stringify({ type: 'resource.res', id: 'r', success: true, resources: [{ ...resource, tool_path: '/x' }] })), null);
  assert.ok(parseServerMessage(JSON.stringify({ type: 'connection.register.result', id: 'c', success: true, client: { name: 'webui-1', client_type: 'webui' } })));
  assert.equal(parseServerMessage(JSON.stringify({ type: 'connection.register.result', id: 'c', success: true, client: { address: '/clients/x', client_type: 'webui' } })), null);
  assert.equal(parseServerMessage(JSON.stringify({ type: 'connection.register.result', id: 'c', success: true, client: { name: 'webui-1', client_type: 'cli' } })), null);
});

test('strict message parser rejects replay and images in nested payloads', () => {
  for (const bad of [
    { type: 'assistant', content: 'bad', replay: null },
    { type: 'user', content: 'bad', images: [] },
    { type: 'inject', messages: [{ type: 'user', content: 'bad', images: [] }] },
  ]) assert.equal(isAgentMessage(bad), false);
});

/* ------------------------------------------------------------------ */
/* Store lifecycle and selection                                      */
/* ------------------------------------------------------------------ */

test('registration queries Workspace and active Agents without global state', () => {
  const e = setup();
  try {
    assert.deepEqual(
      e.sent.slice(0, 3).map((x) => x.type),
      ['connection.register', 'workspace.req', 'agent.req'],
    );
    assert.equal(e.store.registeredClient?.name, 'webui-test');
    assert.equal(e.store.selectedAgent, address);
    assert.deepEqual(e.store.toolOptions, ['read_file']);
    assert.equal(e.store.toolDefinitions.get(address)?.[0]?.description, 'Read a file');
    assert.ok(e.sent.some((x) => x.type === 'agent.usage.req'));
  } finally {
    e.cleanup();
  }
});

test('workspace snapshots, selection and sidebar use aliases and registration categories', () => {
  const e = setup();
  try {
    assert.equal(e.store.sidebarTree.workspaces[0]?.name, 'Demo');
    assert.equal(e.store.sidebarTree.workspaces[0]?.agents[0]?.name, 'Assistant');
    assert.equal(e.store.sidebarTree.workspaces[0]?.agents[0]?.id, address);
    assert.equal(e.store.selectedWorkspace?.name, 'Demo');
    assert.equal(e.store.selectedAgentState?.status, 'running');
    assert.equal(e.store.selectedAgentReady, true);
  } finally {
    e.cleanup();
  }
});

test('agent.sync replaces full active collection and status stays independent of turn', () => {
  const e = setup();
  try {
    e.receive({ type: 'agent.turn.sync', address, turn: null });
    assert.equal(e.store.selectedAgentIdle, true);
    e.receive({ type: 'agent.turn.sync', address, turn: 'turn-1' });
    assert.equal(e.store.selectedAgentWorking, true);
    e.receive({ type: 'agent.sync', agents: [{ ...agent, status: 'closing' }] });
    assert.equal(e.store.selectedAgentState?.status, 'closing');
    assert.equal(e.store.selectedAgentReady, false);
  } finally {
    e.cleanup();
  }
});

test('older history follows the paging cursor and stops at the oldest page', () => {
  const e = setup();
  try {
    const first = e.sent.find((wire) => wire.type === 'agent.history.req')!;
    e.receive({ ...page(first.id, [historyRecord(10, 'new')], 5) });
    e.store.loadOlderHistory();
    const older = e.sent.filter((wire) => wire.type === 'agent.history.req').at(-1)!;
    assert.equal(older.message.before_sequence, 10);
    e.store.loadOlderHistory();
    assert.equal(e.sent.filter((wire) => wire.type === 'agent.history.req').length, 2);
    e.receive({ ...page(older.id, [historyRecord(1, 'old')], null) });
    e.store.loadOlderHistory();
    assert.equal(e.sent.filter((wire) => wire.type === 'agent.history.req').length, 2);
  } finally {
    e.cleanup();
  }
});

test('history and full records merge by real sequence and replace live generations', () => {
  const e = setup();
  try {
    e.receive(chunk(1, 'par'));
    e.receive(full(null, 'generation-1', 'complete'));
    assert.equal(e.store.visibleMessages.length, 1);
    assert.equal(e.store.visibleMessages[0]?.content, 'complete');
    e.receive(chunk(2, 'late'));
    assert.equal(e.store.visibleMessages[0]?.content, 'complete');
    e.receive(
      full(42, null, 'persisted', null, {
        type: 'assistant',
        sequence: 42,
        request_id: 'generation-1',
        content: 'persisted',
        reasoning: null,
        tool_calls: [],
        stop_reason: 'completed',
      }),
    );
    assert.equal(e.store.visibleMessages.length, 1);
    assert.equal(e.store.visibleMessages[0]?.content, 'persisted');
    assert.equal(e.store.visibleMessages[0]?.sequence, 42);
  } finally {
    e.cleanup();
  }
});

test('log page cursors stay with their Agent when the selection changes', () => {
  const second = { ...agent, address: '/demo/second', creator: { address: workspace, task_id: 'second' } };
  const e = setup([ws], [agent, second]);
  try {
    e.store.selectAgent(address, workspace);
    e.store.loadLogHistory();
    const first = e.sent.at(-1);
    assert.equal(first.type, 'agent.log.req');
    e.store.selectAgent(second.address, workspace);
    e.receive({ type: 'agent.log.res', id: first.id, address, success: true,
      records: [], next_before_sequence: 42, next_after_sequence: null });
    e.store.loadLogHistory();
    const next = e.sent.at(-1);
    assert.deepEqual(next.message, { address: second.address, limit: 50 });
    e.receive({ type: 'agent.log.res', id: next.id, address: second.address, success: true,
      records: [], next_before_sequence: null, next_after_sequence: null });
    assert.equal(e.store.agentLogHistoryLoaded, true);
    e.store.selectAgent(address, workspace);
    assert.equal(e.store.agentLogHistoryLoaded, false);
    e.store.loadLogHistory();
    assert.equal(e.sent.at(-1).message.before_sequence, 42);
  } finally {
    e.cleanup();
  }
});

test('chunk snapshots overwrite accumulated text instead of appending', () => {
  const e = setup();
  try {
    e.receive(chunk(1, 'a'));
    e.receive(chunk(2, 'ab', 'think'));
    e.receive(chunk(1, 'stale'));
    assert.equal(e.store.visibleMessages[0]?.content, 'ab');
    assert.equal(e.store.visibleMessages[0]?.thinking, 'think');
  } finally {
    e.cleanup();
  }
});

/* ------------------------------------------------------------------ */
/* Commands and operations                                            */
/* ------------------------------------------------------------------ */

test('sendMessage sends one named user frame without wake or MCL wrappers', async () => {
  const e = setup();
  try {
    const before = e.sent.length;
    const p = e.store.sendMessage(' hello ', [
      { media_type: 'image/png', data: 'YWJj' },
    ]);
    const wire = e.sent.at(-1)!;
    assert.equal(wire.type, 'agent.message.send');
    assert.equal(e.sent.length, before + 1);
    assert.deepEqual(wire.message, {
      address,
      messages: [
        {
          type: 'user',
          content: 'hello',
          data: [{ media_type: 'image/png', data: 'YWJj' }],
        },
      ],
    });
    e.receive({
      type: 'agent.message.send.result',
      id: wire.id,
      success: true,
      data: true,
    });
    assert.equal(await p, true);
    assert.ok(!e.sent.some((x) => x.type === 'mcl.execute'));
    assert.ok(!e.sent.some((x) => x.type === 'agent.wake'));
  } finally {
    e.cleanup();
  }
});

test('sendMessage failure surfaces protocol code and does not auto retry', async () => {
  const e = setup();
  try {
    const p = e.store.sendMessage('keep');
    const wire = e.sent.at(-1)!;
    e.receive({
      type: 'agent.message.send.result',
      id: wire.id,
      success: false,
      error: { code: 'Rejected', message: 'send rejected', details: { reason: 'x' } },
    });
    await assert.rejects(p, (error: Error & { code?: string; details?: unknown }) => {
      assert.equal(error.message, 'send rejected');
      assert.equal(error.code, 'Rejected');
      assert.deepEqual(error.details, { reason: 'x' });
      return true;
    });
    assert.equal(e.sent.filter((x) => x.type === 'agent.message.send').length, 1);
  } finally {
    e.cleanup();
  }
});

test('selectModel persists, reads full inference and activates in order', async () => {
  const e = setup();
  try {
    const p = e.store.selectModel('route-a');
    const set = e.sent.at(-1)!;
    assert.equal(set.type, 'agent.config.set');
    assert.deepEqual(set.message, { address, path: 'inference.model', value: 'route-a' });
    e.receive({ type: 'agent.config.set.result', ...operationResult(set.id, true) });
    await e.tick();
    const get = e.sent.at(-1)!;
    assert.equal(get.type, 'agent.config.get');
    assert.deepEqual(get.message, { address });
    e.receive({
      type: 'agent.config.get.result',
      ...operationResult(get.id, {
        inference: { model: 'route-a', temperature: 0.2 },
        driver_task: { agent: workspace, task_id: 'driver-1' },
      }),
    });
    await e.tick();
    const apply = e.sent.at(-1)!;
    assert.equal(apply.type, 'agent.model.set');
    assert.deepEqual(apply.message, {
      address,
      parameters: { model: 'route-a', temperature: 0.2 },
    });
    e.receive({ type: 'agent.model.set.result', ...operationResult(apply.id, true) });
    await p;
  } finally {
    e.cleanup();
  }
});

test('selectModel reports partial success when persisted route fails to activate', async () => {
  const e = setup();
  try {
    const p = e.store.selectModel('route-a');
    const set = e.sent.at(-1)!;
    e.receive({ type: 'agent.config.set.result', ...operationResult(set.id, true) });
    await e.tick();
    const get = e.sent.at(-1)!;
    e.receive({
      type: 'agent.config.get.result',
      ...operationResult(get.id, { inference: { model: 'route-a' } }),
    });
    await e.tick();
    const apply = e.sent.at(-1)!;
    assert.equal(apply.type, 'agent.model.set');
    e.receive({
      type: 'agent.model.set.result',
      id: apply.id,
      success: false,
      error: { code: 'InvalidModelRoute', message: 'missing route' },
    });
    await assert.rejects(p, /saved but activation failed: missing route/);
  } finally {
    e.cleanup();
  }
});

test('selectModel stops when inference read does not retain the selected route id', async () => {
  const e = setup();
  try {
    const p = e.store.selectModel('route-a');
    const set = e.sent.at(-1)!;
    e.receive({ type: 'agent.config.set.result', ...operationResult(set.id, true) });
    await e.tick();
    const get = e.sent.at(-1)!;
    e.receive({
      type: 'agent.config.get.result',
      ...operationResult(get.id, { inference: { model: 'other' } }),
    });
    await assert.rejects(p, /Inference settings are unavailable/);
    assert.ok(!e.sent.some((x) => x.type === 'agent.model.set'));
  } finally {
    e.cleanup();
  }
});

test('compactContext reads driver_task and dispatches task_send through agent.tool.call', async () => {
  const e = setup();
  try {
    const p = e.store.compactContext();
    const get = e.sent.at(-1)!;
    assert.equal(get.type, 'agent.config.get');
    e.receive({
      type: 'agent.config.get.result',
      ...operationResult(get.id, {
        driver_task: { agent: '/demo', task_id: 'driver-7' },
      }),
    });
    await e.tick();
    const call = e.sent.at(-1)!;
    assert.equal(call.type, 'agent.tool.call');
    const message = call.message as {
      address: string;
      messages: Array<{ type: string; tool_calls: Array<{ id: string; tool_name: string; arguments: string }> }>;
      turn?: string;
    };
    assert.equal(message.address, address);
    assert.equal('turn' in message, false);
    assert.equal(message.messages.length, 1);
    assert.equal(message.messages[0]?.type, 'assistant');
    const toolCall = message.messages[0]!.tool_calls[0]!;
    assert.equal(toolCall.tool_name, 'task_send');
    assert.deepEqual(JSON.parse(toolCall.arguments), {
      task_id: { agent: '/demo', task_id: 'driver-7' },
      value: { type: 'compact' },
    });
    e.receive({
      type: 'agent.tool.call.result',
      ...operationResult(call.id, [
        {
          type: 'tool_call',
          tool_call_id: toolCall.id,
          tool_name: 'task_send',
          content: 'delivered',
          data: [],
          failed: false,
        },
      ]),
    });
    await p;
  } finally {
    e.cleanup();
  }
});

test('compactContext rejects tool business failure and missing driver_task', async () => {
  const e = setup();
  try {
    const first = e.store.compactContext();
    const get = e.sent.at(-1)!;
    e.receive({ type: 'agent.config.get.result', ...operationResult(get.id, {}) });
    await assert.rejects(first, /Driver task target is unavailable/);
    const second = e.store.compactContext();
    const get2 = e.sent.at(-1)!;
    e.receive({
      type: 'agent.config.get.result',
      ...operationResult(get2.id, { driver_task: { agent: '/demo', task_id: 'driver-7' } }),
    });
    await e.tick();
    const call = e.sent.at(-1)!;
    e.receive({
      type: 'agent.tool.call.result',
      ...operationResult(call.id, [
        {
          type: 'tool_call',
          tool_call_id: 'x',
          tool_name: 'task_send',
          content: 'nope',
          data: [],
          failed: true,
        },
      ]),
    });
    await assert.rejects(second, /Compaction task delivery failed/);
  } finally {
    e.cleanup();
  }
});

test('tool calls return result messages, including business failures and empty call lists', async () => {
  const e = setup();
  try {
    const p = e.store.callAgentTools([
      {
        type: 'assistant',
        tool_calls: [{ id: 'call-1', tool_name: 'read_file', arguments: '{}' }],
      },
    ]);
    const wire = e.sent.at(-1)!;
    assert.equal(wire.type, 'agent.tool.call');
    e.receive({
      type: 'agent.tool.call.result',
      ...operationResult(wire.id, [
        {
          type: 'tool_call',
          tool_call_id: 'call-1',
          tool_name: 'read_file',
          content: 'failed',
          data: [],
          failed: true,
        },
      ]),
    });
    const results = await p;
    assert.equal(results.length, 1);
    assert.equal(results[0].failed, true);

    const empty = e.store.callAgentTools([{ type: 'assistant', tool_calls: [] }]);
    const emptyWire = e.sent.at(-1)!;
    e.receive({ type: 'agent.tool.call.result', ...operationResult(emptyWire.id, []) });
    assert.deepEqual(await empty, []);
    await assert.rejects(
      e.store.callAgentTools([
        { type: 'assistant', tool_calls: [] },
        { type: 'assistant', tool_calls: [] },
      ]),
      /exactly one assistant/,
    );
    await assert.rejects(
      e.store.callAgentTools([{ type: 'user', content: 'x' }]),
      /exactly one assistant/,
    );
  } finally {
    e.cleanup();
  }
});

test('evaluate, config and block operations use named requests and direct data', async () => {
  const e = setup();
  try {
    const evalP = e.store.evaluateAgent('conversation[-2:]');
    const evaluate = e.sent.at(-1)!;
    assert.equal(evaluate.type, 'agent.evaluate');
    assert.deepEqual(evaluate.message, { address, expression: 'conversation[-2:]' });
    e.receive({
      type: 'agent.evaluate.result',
      ...operationResult(evaluate.id, [{ type: 'user', content: 'hi' }]),
    });
    assert.deepEqual(await evalP, [{ type: 'user', content: 'hi' }]);
    await assert.rejects(e.store.evaluateAgent('   '), /expression/);

    const configP = e.store.getAgentConfig();
    const get = e.sent.at(-1)!;
    assert.equal(get.type, 'agent.config.get');
    e.receive({
      type: 'agent.config.get.result',
      ...operationResult(get.id, { display: { language: 'zh' } }),
    });
    assert.deepEqual(await configP, { display: { language: 'zh' } });

    const setP = e.store.setAgentConfig('display.language', 'zh');
    const set = e.sent.at(-1)!;
    assert.equal(set.type, 'agent.config.set');
    assert.deepEqual(set.message, { address, path: 'display.language', value: 'zh' });
    e.receive({ type: 'agent.config.set.result', ...operationResult(set.id, true) });
    assert.equal(await setP, true);

    const delP = e.store.deleteAgentConfig('display.language');
    const del = e.sent.at(-1)!;
    assert.equal(del.type, 'agent.config.delete');
    e.receive({ type: 'agent.config.delete.result', ...operationResult(del.id, true) });
    assert.equal(await delP, true);

    const createP = e.store.createAgentBlock('notes', true);
    const create = e.sent.at(-1)!;
    assert.equal(create.type, 'agent.block.create');
    assert.deepEqual(create.message, { address, block: 'notes', temporary: true });
    e.receive({ type: 'agent.block.create.result', ...operationResult(create.id, true) });
    assert.equal(await createP, true);

    const messages = [{ type: 'user', content: 'hi' }];
    const setBlockP = e.store.setAgentBlock('notes', messages);
    const setBlock = e.sent.at(-1)!;
    assert.equal(setBlock.type, 'agent.block.set');
    assert.deepEqual(setBlock.message, { address, block: 'notes', messages });
    e.receive({ type: 'agent.block.set.result', ...operationResult(setBlock.id, true) });
    assert.equal(await setBlockP, true);

    const appendP = e.store.appendAgentBlock('notes', messages);
    const append = e.sent.at(-1)!;
    assert.equal(append.type, 'agent.block.append');
    e.receive({ type: 'agent.block.append.result', ...operationResult(append.id, true) });
    assert.equal(await appendP, true);

    const snapshotsP = e.store.listAgentBlockSnapshots('notes');
    const snapshots = e.sent.at(-1)!;
    assert.equal(snapshots.type, 'agent.block.snapshots');
    e.receive({
      type: 'agent.block.snapshots.result',
      ...operationResult(snapshots.id, {
        timeline: { file_name: 'notes/timeline.sqlite', upstream_id: 1 },
        snapshots: [{ snapshot_id: 1, file_name: 'notes/snapshot_1.sqlite', upstream_id: null }],
      }),
    });
    const listed = await snapshotsP;
    assert.equal((listed.snapshots[0] as { snapshot_id: bigint }).snapshot_id, 1n);

    const restoreP = e.store.restoreAgentBlock('notes', 1n);
    const restore = e.sent.at(-1)!;
    assert.equal(restore.type, 'agent.block.restore');
    assert.deepEqual(restore.message, { address, block: 'notes', id: 1 });
    e.receive({ type: 'agent.block.restore.result', ...operationResult(restore.id, true) });
    assert.equal(await restoreP, true);
    await assert.rejects(e.store.createAgentBlock('bad/name'), /Block name/);
  } finally {
    e.cleanup();
  }
});

test('turn start/finish, wake and tool import use named operations', async () => {
  const e = setup();
  try {
    const startP = e.store.startAgentTurn();
    const start = e.sent.at(-1)!;
    assert.equal(start.type, 'agent.turn.start');
    e.receive({ type: 'agent.turn.start.result', ...operationResult(start.id, 'turn-1') });
    assert.equal(await startP, 'turn-1');

    const finishP = e.store.finishAgentTurn('turn-1');
    const finish = e.sent.at(-1)!;
    assert.equal(finish.type, 'agent.turn.finish');
    assert.deepEqual(finish.message, { address, turn: 'turn-1' });
    e.receive({ type: 'agent.turn.finish.result', ...operationResult(finish.id, true) });
    assert.equal(await finishP, true);

    const wakeP = e.store.wakeAgent();
    const wake = e.sent.at(-1)!;
    assert.equal(wake.type, 'agent.wake');
    e.receive({ type: 'agent.wake.result', ...operationResult(wake.id, true) });
    assert.equal(await wakeP, true);

    const importP = e.store.importAgentTool('lookup', 'tool:margatroid/lookup:dev');
    const imported = e.sent.at(-1)!;
    assert.equal(imported.type, 'agent.tool.import');
    assert.deepEqual(imported.message, {
      address,
      alias: 'lookup',
      locator: 'tool:margatroid/lookup:dev',
    });
    e.receive({ type: 'agent.tool.import.result', ...operationResult(imported.id, true) });
    assert.equal(await importP, true);
    await assert.rejects(e.store.importAgentTool('bad alias', 'tool:a/b:c'), /alias/);
  } finally {
    e.cleanup();
  }
});

test('abortTurn uses the current turn and ignores unrelated or stale receipts', async () => {
  const e = setup();
  try {
    e.receive({ type: 'agent.turn.sync', address, turn: 'turn-1' });
    const p = e.store.abortTurn();
    const wire = e.sent.at(-1)!;
    assert.equal(wire.type, 'agent.turn.abort');
    assert.deepEqual(wire.message, { address, turn: 'turn-1' });
    e.receive({
      type: 'agent.turn.abort.result',
      id: 'unrelated',
      success: true,
    });
    e.receive({ type: 'agent.turn.abort.result', id: wire.id, success: true });
    await p;
    e.receive({ type: 'agent.turn.sync', address, turn: null });
    assert.equal(e.store.canAbortTurn, false);
  } finally {
    e.cleanup();
  }
});

test('single-message edits use the read revision and never send neighbouring messages', async () => {
  const e = setup();
  try {
    const block = 'conversation';
    const revision = 'c'.repeat(64);
    const rows = [1, 2, 3].map(sequence => ({ type: 'user', content: `${sequence}`, sequence }));
    const read = e.store.readAgentBlock(block);
    const query = e.sent.at(-1)!;
    assert.equal(query.type, 'agent.block.read');
    assert.deepEqual(query.message, { address, block });
    e.receive({ type: 'agent.block.read.result', ...operationResult(query.id, { messages: rows, revision }) });
    assert.deepEqual(await read, { messages: rows, revision });
    const mark = e.sent.length;
    await assert.rejects(e.store.editAgentBlockMessage(block, 1, revision, rows[1]), /sequence/);
    await assert.rejects(e.store.editAgentBlockMessage(block, -1, revision, null), /index/);
    await assert.rejects(e.store.editAgentBlockMessage(block, 1, '', null), /revision/);
    assert.equal(e.sent.length, mark);
    const replacement = { type: 'user', content: 'changed' };
    for (const item of [replacement, null]) {
      const write = e.store.editAgentBlockMessage(block, 1, revision, item);
      const command = e.sent.at(-1)!;
      assert.equal(command.type, 'agent.block.edit');
      assert.deepEqual(command.message, { address, block, index: 1, revision, messages: item ? [item] : [] });
      if (item) {
        e.receive({ type: 'agent.block.edit.result', ...operationResult(command.id) });
        assert.equal(await write, true);
      } else {
        e.receive({ type: 'agent.block.edit.result', id: command.id, success: false,
          error: { code: 'BlockConflict', message: 'context changed' } });
        await assert.rejects(write, { code: 'BlockConflict' });
      }
    }
    assert.equal(e.sent.length, mark + 2);
  } finally {
    e.cleanup();
  }
});

test('wrapper and config document operations send only the requested command', async () => {
  const e = setup();
  try {
    const check = e.store.captureAgentTarget();
    for (const alias of ['read_only', null]) {
      const mark = e.sent.length;
      const pending = e.store.setAgentWrapper(alias);
      const wire = e.sent.at(-1)!;
      assert.equal(wire.type, 'agent.wrapper.set');
      assert.deepEqual(wire.message, { address, alias });
      e.receive({ type: 'agent.wrapper.set.result', ...operationResult(wire.id) });
      assert.equal(await pending, true);
      assert.equal(e.sent.length, mark + 1);
      e.receive({ type: 'agent.sync', agents: [{ ...agent, sandbox: alias }] });
      assert.doesNotThrow(check);
    }
    const revision = 'ab01'.repeat(16);
    const content = '# unchanged formatting\n';
    const read = e.store.readAgentConfig();
    const get = e.sent.at(-1)!;
    assert.equal(get.type, 'agent.config.read');
    assert.deepEqual(get.message, { address });
    e.receive({ type: 'agent.config.read.result', ...operationResult(get.id, { content, revision }) });
    assert.deepEqual(await read, { content, revision });
    const update = e.store.updateAgentConfig(content, revision);
    const put = e.sent.at(-1)!;
    assert.equal(put.type, 'agent.config.update');
    assert.deepEqual(put.message, { address, content, revision });
    e.receive({ type: 'agent.config.update.result', ...operationResult(put.id) });
    assert.equal(await update, true);
  } finally {
    e.cleanup();
  }
});

test('wrapper requires alias and config document requires a bare lowercase hex revision', async () => {
  const e = setup();
  try {
    const mark = e.sent.length;
    await assert.rejects(e.store.setAgentWrapper(), /alias/);
    const hex = 'a'.repeat(64);
    const parse = (data: unknown) => parseServerMessage(JSON.stringify({
      type: 'agent.config.read.result', ...operationResult('read', data),
    }));
    for (const revision of [hex.slice(1), hex + '0', hex.toUpperCase(), 'g'.repeat(64), `sha256:${hex}`]) {
      assert.equal(parse({ content: '', revision }), null);
      await assert.rejects(e.store.updateAgentConfig('', revision), /revision/);
    }
    assert.equal(parse({ content: null, revision: hex }), null);
    assert.equal(parse({ content: '', revision: hex, extra: true }), null);
    for (const type of ['agent.wrapper.set.result', 'agent.config.update.result'])
      assert.equal(parseServerMessage(JSON.stringify({ type, ...operationResult('op', false) })), null);
    assert.equal(e.sent.length, mark);
  } finally {
    e.cleanup();
  }
});

test('captured agent rejects route round trips, instance replacement and closing', () => {
  const e = setup();
  try {
    const route = e.store.captureAgentTarget();
    e.store.selectAgent(null);
    e.store.selectAgent(address);
    assert.throws(route);
    const instance = e.store.captureAgentTarget();
    const replacement = { ...agent, creator: { ...agent.creator, task_id: 'task:replacement' } };
    e.receive({ type: 'agent.sync', agents: [replacement] });
    assert.throws(instance);
    e.receive({ type: 'agent.sync', agents: [agent] });
    assert.throws(instance);
    const running = e.store.captureAgentTarget();
    e.receive({ type: 'agent.sync', agents: [{ ...agent, status: 'closing' }] });
    assert.throws(running);
    assert.throws(() => e.store.captureAgentTarget());
  } finally {
    e.cleanup();
  }
});

test('reconnect rejects in-flight operations and requeries usage', async () => {
  const e = setup();
  try {
    const check = e.store.captureAgentTarget();
    const pending = e.store.sendMessage('before reconnect');
    const wire = e.sent.at(-1)!;
    assert.equal(wire.type, 'agent.message.send');
    const mark = e.sent.length;
    e.store.connect();
    await assert.rejects(pending, /Backend WebSocket closed/);
    e.sockets.at(-1)!.onopen?.();
    const register = e.sent.at(-1)!;
    e.receive({
      type: 'connection.register.result',
      id: register.id,
      success: true,
      client: { name: 'webui-reconnect', client_type: 'webui' },
    });
    const after = e.sent.slice(mark);
    const workspaceReq = after.find((x) => x.type === 'workspace.req')!;
    e.receive({ type: 'workspace.res', id: workspaceReq.id, success: true, workspaces: [ws] });
    const agentReq = after.find((x) => x.type === 'agent.req')!;
    e.receive({ type: 'agent.res', id: agentReq.id, success: true, agents: [agent] });
    assert.ok(e.sent.slice(mark).some((x) => x.type === 'agent.usage.req'));
    assert.throws(check);
    e.receive({
      type: 'agent.message.send.result',
      id: wire.id,
      success: true,
      data: true,
    });
  } finally {
    e.cleanup();
  }
});

test('same-address agent replacement clears instance state and rejects old results', async () => {
  const e = setup();
  try {
    const pending = e.store.sendMessage('in flight');
    const oldWire = e.sent.at(-1)!;
    e.receive({
      type: 'agent.usage.sync',
      address,
      revision: 5,
      usage: usageSnapshot(),
    });
    assert.equal(e.store.selectedAgentUsage?.revision, 5n);
    const replacement = {
      ...agent,
      creator: { ...agent.creator, task_id: 'task:replacement' },
    };
    e.receive({ type: 'agent.sync', agents: [replacement] });
    assert.equal(e.store.selectedAgent, address);
    assert.equal(e.store.selectedAgentUsage, null);
    e.receive({
      type: 'agent.message.send.result',
      id: oldWire.id,
      success: true,
      data: true,
    });
    await assert.rejects(pending, /Agent instance changed/);
    const requests = e.sent.filter((x) => x.type === 'agent.usage.req');
    assert.equal(requests.length, 2);
    e.receive({
      type: 'agent.usage.res',
      id: requests[1]!.id,
      success: true,
      address,
      revision: 1,
      usage: usageSnapshot(10, 2, 0, 10, 1),
    });
    assert.equal(e.store.selectedAgentUsage?.revision, 1n);
  } finally {
    e.cleanup();
  }
});

/* ------------------------------------------------------------------ */
/* Usage, streaming groups and components                             */
/* ------------------------------------------------------------------ */

test('agent usage queries the selected identity and keeps the highest revision', () => {
  const e = setup();
  try {
    const request = e.sent.find((wire) => wire.type === 'agent.usage.req')!;
    e.receive({ type: 'agent.usage.sync', address, revision: 12, usage: usageSnapshot(170, 35, 40, 120, 4) });
    assert.equal(e.store.selectedAgentUsage?.revision, 12n);
    e.receive({
      type: 'agent.usage.res',
      id: request.id,
      success: true,
      address,
      revision: 9,
      usage: usageSnapshot(),
    });
    assert.equal(e.store.selectedAgentUsage?.revision, 12n);
    e.receive({ type: 'agent.usage.sync', address, revision: 12, usage: usageSnapshot(999, 999, 0, 0, 0) });
    assert.equal(e.store.selectedAgentUsage?.usage.input_tokens, 170n);
    e.receive({ type: 'agent.usage.sync', address, revision: 15, usage: usageSnapshot(200, 50, 50, 150, 6) });
    assert.equal(e.store.selectedAgentUsage?.revision, 15n);
    assert.equal(e.store.selectedAgentUsage?.usage.inference_count, 6n);
  } finally {
    e.cleanup();
  }
});

test('agent usage failure keeps the snapshot and reports the error', () => {
  const e = setup();
  try {
    const request = e.sent.find((wire) => wire.type === 'agent.usage.req')!;
    e.receive({ type: 'agent.usage.sync', address, revision: 3, usage: usageSnapshot(60, 10, 20, 60, 1) });
    e.receive({
      type: 'agent.usage.res',
      id: request.id,
      success: false,
      address,
      error: { code: 'StorageMissing', message: 'Agent storage is missing' },
    });
    assert.equal(e.store.selectedAgentUsage?.revision, 3n);
    assert.equal(e.store.selectedAgentUsageError, 'Agent storage is missing');
    e.receive({ type: 'agent.usage.sync', address, revision: 4, usage: usageSnapshot(70, 12, 20, 70, 2) });
    assert.equal(e.store.selectedAgentUsageError, '');
  } finally {
    e.cleanup();
  }
});

test('lifetime usage metrics use the reported-cache denominator and lossless integers', () => {
  const metrics = usageMetrics({
    input_tokens: 18446744073709551615n,
    output_tokens: 30n,
    cache_hit_tokens: 40n,
    cache_reported_input_tokens: 100n,
    inference_count: 3n,
  });
  assert.equal(metrics.find((metric) => metric.label === 'Hit')?.value, '40.0%');
  assert.equal(metrics.find((metric) => metric.label === 'Calls')?.value, '3');
  assert.equal(metrics.find((metric) => metric.label === 'In')?.value, '18446744t');
  const unknown = cacheHitRate(40n, 0n);
  assert.equal(unknown.known, false);
  assert.equal(unknown.value, 'Unknown');
  assert.equal(compactTokenNumber(1500n), '1.5k');
  assert.equal(compactTokenNumber(1_500_000_000_000n), '1.5t');
});

test('process groups fold compact/retry text and keep failed terminal errors visible', () => {
  const entries = groupProcessEntries(
    historyEntries(
      history([
        {
          sequence: 1,
          turn: 'turn-1',
          kind: 'message',
          content: '',
          payload: { type: 'tag', sequence: 1, tag: { token: 'group-1', inference: {} } },
          created_at_ms: 1,
        },
        {
          sequence: 2,
          turn: 'turn-1',
          kind: 'message',
          content: 'partial answer',
          payload: {
            type: 'assistant',
            sequence: 2,
            content: 'partial answer',
            reasoning: 'partial thought',
            tool_calls: [],
            stop_reason: 'length',
            tag: { token: 'group-1' },
          },
          created_at_ms: 2,
        },
        {
          sequence: 3,
          turn: 'turn-1',
          kind: 'message',
          content: 'upstream failed',
          payload: { type: 'error', sequence: 3, message: 'upstream failed', tag: { token: 'group-1' } },
          created_at_ms: 3,
        },
        {
          sequence: 4,
          turn: 'turn-1',
          kind: 'message',
          content: '',
          payload: { type: 'tag', sequence: 4, tag: { token: 'group-1', failed: {} } },
          created_at_ms: 4,
        },
      ]),
    ),
  );
  const summary = entries.find((entry) => entry.kind === 'tagGroup');
  assert.equal(summary?.tagGroup?.status, 'failed');
  assert.equal(summary?.tagGroup?.error, 'upstream failed');
  assert.ok(entries.some((entry) => entry.role === 'assistant' && entry.content === 'partial answer'));
  assert.ok(!entries.some((entry) => entry.role === 'error'));
});

test('retry tags and successful compact/assistant groups collapse correctly', () => {
  const retrying = groupProcessEntries(
    historyEntries(
      history([
        {
          sequence: 1,
          turn: 'turn-1',
          kind: 'message',
          content: '',
          payload: { type: 'tag', sequence: 1, tag: { token: 'g', retry: { attempt: 2, total: 5 } } },
          created_at_ms: 1,
        },
        {
          sequence: 2,
          turn: 'turn-1',
          kind: 'message',
          content: 'temporary',
          payload: { type: 'error', sequence: 2, message: 'temporary', tag: { token: 'g' } },
          created_at_ms: 2,
        },
      ]),
    ),
  );
  assert.equal(retrying.find((entry) => entry.kind === 'tagGroup')?.tagGroup?.status, 'retrying');
  const compact = groupProcessEntries(
    historyEntries(
      history([
        {
          sequence: 1,
          turn: 'turn-1',
          kind: 'message',
          content: '',
          payload: { type: 'tag', sequence: 1, tag: { token: 'c', compact: {} } },
          created_at_ms: 1,
        },
        {
          sequence: 2,
          turn: 'turn-1',
          kind: 'message',
          content: 'summary',
          payload: { type: 'assistant', sequence: 2, content: 'summary', tool_calls: [], tag: { token: 'c' } },
          created_at_ms: 2,
        },
      ]),
    ),
  );
  assert.equal(compact.find((entry) => entry.kind === 'tagGroup')?.tagGroup?.status, 'compacted');
  const recovered = groupProcessEntries(
    historyEntries(
      history([
        {
          sequence: 1,
          turn: 'turn-1',
          kind: 'message',
          content: '',
          payload: { type: 'tag', sequence: 1, tag: { token: 'r' } },
          created_at_ms: 1,
        },
        {
          sequence: 2,
          turn: 'turn-1',
          kind: 'message',
          content: 'answer',
          payload: { type: 'assistant', sequence: 2, content: 'answer', tool_calls: [], tag: { token: 'r' } },
          created_at_ms: 2,
        },
      ]),
    ),
  );
  assert.ok(!recovered.some((entry) => entry.kind === 'tagGroup'));
});

test('sidebar tree renders registrations and emits runtime targets without mutation menus', async () => {
  class Host {
    parent: Host | null = null;
    children: Host[] = [];
    props: Record<string, unknown> = {};
    text = '';
    constructor(public type: string) {
      markRaw(this);
    }
  }
  const descendants = (node: Host): Host[] =>
    node.children.flatMap((child) => [child, ...descendants(child)]);
  const renderer = createRenderer<Host, Host>({
    createElement: (type) => new Host(type),
    createText: (text) => Object.assign(new Host('text'), { text }),
    createComment: (text) => Object.assign(new Host('comment'), { text }),
    setText: (node, text) => {
      node.text = text;
    },
    setElementText: (node, text) => {
      node.text = text;
      node.children = [];
    },
    parentNode: (node) => node.parent,
    nextSibling: (node) => node.parent?.children[node.parent.children.indexOf(node) + 1] ?? null,
    patchProp: (node, key, _old, value) => {
      node.props[key] = value;
    },
    insert: (node, parent, anchor) => {
      if (node.parent) node.parent.children.splice(node.parent.children.indexOf(node), 1);
      node.parent = parent;
      const index = anchor ? parent.children.indexOf(anchor) : -1;
      if (index < 0) parent.children.push(node);
      else parent.children.splice(index, 0, node);
    },
    remove: (node) => {
      if (node.parent) node.parent.children.splice(node.parent.children.indexOf(node), 1);
      node.parent = null;
    },
  });
  const state: AgentState = {
    workspace: { id: workspace, name: 'Demo', project_root: '/project' },
    agent: address,
    creator: agent.creator,
    status: 'running',
    turn: null,
    sandbox: 'workspace_write',
    tools: ['read_file'],
    sandboxes: ['workspace_write', 'read_only'],
    model: agent.model,
    queued_commands: 0,
    pending_command: null,
    error: null,
  };
  const model = buildWorkspaceSidebar([ws], [state], workspace, address);
  const events: unknown[][] = [];
  const root = new Host('root');
  const app = renderer.createApp({
    render: () =>
      h(SidebarTree, {
        model,
        pending: false,
        offline: false,
        onSelectWorkspace: (...args: unknown[]) => events.push(args),
        onToggleWorkspace: (...args: unknown[]) => events.push(args),
        onSelectAgent: (...args: unknown[]) => events.push(args),
        onStartAgent: (...args: unknown[]) => events.push(args),
        onStopAgent: (...args: unknown[]) => events.push(args),
        onArchiveAgent: (...args: unknown[]) => events.push(args),
      }),
  });
  try {
    app.mount(root);
    await nextTick();
    const nodes = descendants(root);
    const button = nodes.find(
      (node) => node.type === 'button' && String(node.props.class).includes('tree-main--agent'),
    )!;
    (button.props.onClick as () => void)();
    assert.deepEqual(events[0], [address, workspace]);
    const actions = nodes.filter(
      (node) => node.type === 'button' && String(node.props.class).includes('tree-action'),
    );
    assert.ok(actions.some((action) => action.props.title === 'Stop agent'));
    const text = (node: Host): string => node.text + node.children.map(text).join('');
    assert.ok(!/New workspace|New session|Rename|Delete|Refresh/.test(text(root)));
  } finally {
    app.unmount();
  }
});
