/* eslint-disable @typescript-eslint/ban-ts-comment */
// @ts-nocheck
/// <reference types="node" />
import { strict as assert } from 'node:assert';
import { test } from 'node:test';
import { createPinia, setActivePinia } from 'pinia';
import { createRenderer, h, markRaw, nextTick } from 'vue';
import '../lib/conversationDisplay.test';
import '../lib/media.test';
import '../i18n/locale.test';
import '../lib/confirm.test';
import '../components/confirmDialog.test';
import '../lib/agentDatabase.test';
import { buildConversationDisplay, collapsedGroupSummary, thinkingPreview } from '../lib/conversationDisplay';
import SidebarTree from '../components/SidebarTree.vue';
import InfoPanel from '../shell/InfoPanel.vue';
import ImagePreview from '../components/ImagePreview.vue';
import { workspaceDownloadUrl, workspaceFileUrl } from '../lib/workspaceUrl';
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
  useWorkbenchStore,
} from './workbench';
import {
  isAgentMessage,
  isBasicAgentMessage,
  isRequestAgentMessage,
  parseServerMessage,
  type AgentInfo,
  type AgentState,
  type BasicAgentMessage,
  type WorkspaceSnapshot,
} from '../types/protocol';
import { followsScroll, readingAnchor } from '../lib/transcript';
import {
  conversationStatus,
  driverErrorNotifications,
  driverErrorNotice,
  syncPayloadLabel,
} from '../lib/syncPayload';
import { formatToolPayload } from '../lib/format';
import { groupProcessEntries } from '../lib/processGroups';
import { cacheHitRate, compactTokenNumber, usageMetrics } from '../lib/usage';
import { buildDriverDocument } from '../lib/driverUi';
import { Marked } from 'marked';
import { fitImagePreview, previewImageFromTarget } from '../lib/imagePreview';
import {
  AGENT_PACKAGE_HEADER,
  AgentPackageError,
  agentPackageFileName,
  agentPackageOrigin,
  exportAgentPackage,
  fetchAgentPackageExport,
  findAgentPackageDriver,
  importAgentPackage,
  importedAgentStartFailure,
  inspectAgentPackage,
  parseAgentPackageImportResult,
  parseAgentPackageInfo,
} from '../lib/agentPackage';
import {
  wireMedia,
  imageMediaType,
  importMedia,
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
      database: { version: 12, current_version: 12, status: 'compatible' },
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
  wrappers: [
    { alias: 'workspace_write', path: '/wrappers/workspace-write/main.sh' },
    { alias: 'read_only', path: '/wrappers/read-only/main.sh' },
  ],
  wrapper: 'workspace_write',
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
  sync_payload: null,
};
interface Wire {
  type: string;
  id: string;
  message: Record<string, unknown>;
}

async function setup(workspaces: WorkspaceSnapshot[] = [ws], agents: AgentInfo[] = [agent]) {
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
  const answerEvaluate = (messages: BasicAgentMessage[] = []) => {
    const wire = [...sent].reverse().find((x) => x.type === 'agent.evaluate');
    if (wire) receive(evaluateReply(wire.id, messages));
    return wire;
  };
  const initialEvaluate = [...sent].reverse().find((x) => x.type === 'agent.evaluate');
  if (initialEvaluate) receive(evaluateReply(initialEvaluate.id, []));
  // Let the evaluate reply settle before the caller starts its assertions.
  await Promise.resolve();
  await Promise.resolve();
  return {
    store,
    sent,
    sockets,
    receive,
    receiveRaw,
    reply,
    tick,
    answerEvaluate,
    initialEvaluate,
    cleanup() {
      store.disconnect();
      globalThis.WebSocket = original;
    },
  };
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
  generation = 'generation-1',
  content = 'complete',
  tag: unknown = null,
  messageOverride?: Record<string, unknown>,
) {
  const message = messageOverride ?? {
    type: 'assistant',
    request_id: generation,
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
    message,
    tag,
  };
}
function evaluateData(messages: BasicAgentMessage[]) {
  return messages;
}
function evaluateReply(id: string, messages: BasicAgentMessage[]) {
  return { type: 'agent.evaluate.result', id, success: true, data: evaluateData(messages) };
}
function blockSync(revision: number) {
  return { type: 'agent.block.sync', address, revision };
}
function logRecord(sequence: number, message: string) {
  return {
    sequence,
    created_at_ms: 1780000000000 + sequence,
    level: 'info',
    source: 'driver',
    stage: 'run',
    message,
    details_json: null,
    context_json: null,
    origin: null,
    raw_error: null,
    traceback: null,
  };
}
function assistant(content: string, requestId?: string) {
  return {
    type: 'assistant' as const,
    ...(requestId ? { request_id: requestId } : {}),
    content,
    reasoning: null,
    tool_calls: [],
    stop_reason: 'completed' as const,
  };
}
function user(content: string) {
  return { type: 'user' as const, content, data: [] };
}
function operationResult(id: string, data: unknown = true) {
  return { success: true, data, id };
}
function partialAssistant(stopReason?: 'length' | 'content_filter' | 'tool_calls') {
  return {
    type: 'assistant' as const,
    content: 'partial',
    reasoning: null,
    tool_calls: [],
    ...(stopReason ? { stop_reason: stopReason } : {}),
  };
}
async function loadMemoryMessages(e, messages: BasicAgentMessage[]) {
  const refresh = e.store.refreshAgentView();
  const wire = e.sent.at(-1)!;
  assert.equal(wire.type, 'agent.evaluate');
  e.receive(evaluateReply(wire.id, messages));
  await refresh;
  await e.tick();
}

/* ------------------------------------------------------------------ */
/* Pure helpers                                                        */
/* ------------------------------------------------------------------ */

test('removing the last route keeps models at the root alongside extra tables', async () => {
  const routes = parseModelConfig('label = "demo"\n[extra]\nkey = "value"\n[[models]]\nid = "one"\n');
  routes.splice(0);
  const text = serializeModelConfig(routes);
  assert.match(text, /^models = \[\]/);
  assert.match(text, /label = "demo"/);
  assert.match(text, /\[extra\]\nkey = "value"/);
});

test('model config form round-trips nested provider config and preserves extras', async () => {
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

test('model config keeps omitted defaults, explicit empties and multiline values', async () => {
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

test('model config validates provider branches and capability constraints', async () => {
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

test('model config routes expose ids without assuming the upstream model name', async () => {
  const routes = parseModelRoutes(
    `[[models]]\nid = 'deepseek-v4.1-flash'\nmodel = 'deepseek-v4.1-flash-test'\nprovider = 'deepseek'\n\n[[models]]\nid = 'other/route'\nmodel = 'internal-route'\n`,
  );
  assert.deepEqual(routes.map((route) => route.id), ['deepseek-v4.1-flash', 'other/route']);
  assert.deepEqual(routes.map((route) => route.model), ['deepseek-v4.1-flash-test', 'internal-route']);
});

test('Workspace Markdown resources map to the encoded HTTP file route', async () => {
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
    'http://127.0.0.1:3939/%2Fdemo/a%20b/%E4%B8%AD.png',
  );
  assert.equal(
    workspaceFileUrl('assets/a b.png', context),
    'http://127.0.0.1:3939/%2Fdemo/assets/a%20b.png',
  );
  assert.equal(
    workspaceFileUrl('assets/a%20b.png', context),
    'http://127.0.0.1:3939/%2Fdemo/assets/a%20b.png',
  );
  assert.equal(
    workspaceFileUrl('assets/中文.png', context),
    'http://127.0.0.1:3939/%2Fdemo/assets/%E4%B8%AD%E6%96%87.png',
  );
  assert.equal(
    workspaceFileUrl('assets/100%.png', context),
    'http://127.0.0.1:3939/%2Fdemo/assets/100%25.png',
  );
  assert.equal(
    workspaceFileUrl('assets/a%2520b.png', context),
    'http://127.0.0.1:3939/%2Fdemo/assets/a%2520b.png',
  );
  assert.equal(
    workspaceFileUrl('assets/a%20b.png?x=1#frag', context),
    'http://127.0.0.1:3939/%2Fdemo/assets/a%20b.png?x=1#frag',
  );
  assert.equal(
    workspaceFileUrl('assets/%2E%2E/mikuji.png', context),
    'http://127.0.0.1:3939/%2Fdemo/mikuji.png',
  );
  assert.equal(workspaceFileUrl('%2E%2E/%2E%2E/escape.png', context), undefined);
  assert.equal(workspaceFileUrl('assets/%2Fescape.png', context), undefined);
  assert.equal(workspaceFileUrl('assets/%5Cescape.png', context), undefined);
  assert.equal(workspaceFileUrl('https://example.test/a.png', context), undefined);
  assert.equal(workspaceFileUrl('data:image/png;base64,AA==', context), undefined);
  assert.equal(workspaceFileUrl('/absolute.png', context), undefined);
  assert.equal(workspaceFileUrl('../../escape.png', context), undefined);
  assert.equal(workspaceFileUrl('./mikuji.png', { workspace: context.workspace }), undefined);
});

test('workspace downloads keep file names, query encoding and fragments intact', () => {
  const path = 'https://example.org/%2Fproject/assets/a%20b%25.pdf';
  assert.equal(workspaceDownloadUrl(path), `${path}?download=1`);
  assert.equal(workspaceDownloadUrl(`${path}?v=1%202#page=3`), `${path}?v=1%202&download=1#page=3`);
});

test('Markdown image and link paths encode once through the workspace route', async () => {
  const context = { workspace: '/project', endpoint: 'ws://127.0.0.1:3939/ws' };
  const parser = new Marked({ gfm: true, breaks: true });
  const base = 'http://127.0.0.1:3939/%2Fproject/';
  const cases = [
    ['![图](assets/test.png)', 'src', `${base}assets/test.png`],
    ['![图](<assets/a b.png>)', 'src', `${base}assets/a%20b.png`],
    ['![图](assets/a%20b.png)', 'src', `${base}assets/a%20b.png`],
    ['![图](assets/中文.png)', 'src', `${base}assets/%E4%B8%AD%E6%96%87.png`],
    ['<img src="assets/a b.png">', 'src', `${base}assets/a%20b.png`],
    ['[文件](<assets/a b.md>)', 'href', `${base}assets/a%20b.md`],
    ['[文件](assets/a%20b.md)', 'href', `${base}assets/a%20b.md`],
    ['[文件](assets/中文.md)', 'href', `${base}assets/%E4%B8%AD%E6%96%87.md`],
  ] as const;
  for (const [source, attribute, expected] of cases) {
    const html = parser.parse(source) as string;
    const value = new RegExp(`${attribute}="([^"]*)"`, 'u').exec(html)?.[1];
    assert.ok(value, source);
    assert.equal(workspaceFileUrl(value, context), expected, source);
  }
  const external = parser.parse('[外链](https://example.test/a%20b.png?x=1)') as string;
  const externalHref = /href="([^"]*)"/u.exec(external)?.[1];
  assert.ok(externalHref);
  assert.equal(workspaceFileUrl(externalHref, context), undefined);
});

test('image preview fits the viewport proportionally and resolves the clicked image', () => {
  assert.deepEqual(
    fitImagePreview({ width: 400, height: 200 }, { width: 1000, height: 800 }),
    { width: 968, height: 484 },
  );
  assert.deepEqual(
    fitImagePreview({ width: 300, height: 1200 }, { width: 1000, height: 800 }),
    { width: 178, height: 712 },
  );
  // Small inline icons scale up too.
  assert.deepEqual(
    fitImagePreview({ width: 16, height: 16 }, { width: 390, height: 844 }),
    { width: 358, height: 358 },
  );
  assert.equal(fitImagePreview({ width: 0, height: 10 }, { width: 1000, height: 800 }), null);
  assert.equal(fitImagePreview({ width: 10, height: 10 }, { width: 0, height: 800 }), null);

  const attributes: Record<string, string> = {
    src: 'assets/original.png',
    alt: '图',
  };
  const image = {
    currentSrc: 'http://127.0.0.1:3939/%2Fproject/assets/original.png',
    src: 'http://127.0.0.1:3939/%2Fproject/assets/original.png',
    getAttribute: (name: string) => attributes[name] ?? null,
  };
  const clickedImage = {
    closest: (selector: string) => (selector === 'img' ? image : null),
  };
  assert.deepEqual(previewImageFromTarget(clickedImage), {
    src: 'http://127.0.0.1:3939/%2Fproject/assets/original.png',
    alt: '图',
  });
  assert.deepEqual(
    previewImageFromTarget({
      closest: (selector: string) => (selector === 'img' ? { src: 'data:image/png;base64,AA==', getAttribute: () => null } : null),
    }),
    { src: 'data:image/png;base64,AA==', alt: '' },
  );
  // Normal links and non-image clicks are ignored.
  assert.equal(
    previewImageFromTarget({
      closest: (selector: string) => (selector === 'img' ? null : { href: 'https://example.test' }),
    }),
    null,
  );
  assert.equal(previewImageFromTarget(null), null);
  assert.equal(previewImageFromTarget('text'), null);
});

test('image preview dialog closes from its backdrop, close button and Escape', async () => {
  class Host {
    parent: Host | null = null;
    children: Host[] = [];
    props: Record<string, unknown> = {};
    text = '';
    constructor(public type: unknown) {
      markRaw(this);
    }
  }
  const makeRenderer = (body: Host) =>
    createRenderer<Host, Host>({
      createElement: (type) => new Host(type),
      createText: (value) => Object.assign(new Host('text'), { text: value }),
      createComment: (value) => Object.assign(new Host('comment'), { text: value }),
      setText: (node, value) => {
        node.text = value;
      },
      setElementText: (node, value) => {
        node.text = value;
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
      querySelector: (selector) => (selector === 'body' ? body : null),
    });
  const descendants = (node: Host): Host[] =>
    node.children.flatMap((child) => [child, ...descendants(child)]);
  const listeners: ((event: unknown) => void)[] = [];
  const previousDocument = (globalThis as Record<string, unknown>).document;
  const previousWindow = (globalThis as Record<string, unknown>).window;
  (globalThis as Record<string, unknown>).document = {
    addEventListener: (type: string, listener: (event: unknown) => void) => {
      if (type === 'keydown') listeners.push(listener);
    },
    removeEventListener: (type: string, listener: (event: unknown) => void) => {
      const index = listeners.indexOf(listener);
      if (type === 'keydown' && index >= 0) listeners.splice(index, 1);
    },
  };
  (globalThis as Record<string, unknown>).window = {
    innerWidth: 1000,
    innerHeight: 800,
    addEventListener: () => {},
    removeEventListener: () => {},
  };
  const body = new Host('body');
  const root = new Host('root');
  const renderer = makeRenderer(body);
  let closed = 0;
  const app = renderer.createApp({
    render: () =>
      h(ImagePreview, {
        src: 'data:image/png;base64,AA==',
        alt: '图',
        onClose: () => {
          closed += 1;
        },
      }),
  });
  try {
    app.mount(root);
    await nextTick();
    await nextTick();
    const overlay = descendants(body).find(
      (node) => node.type === 'div' && String(node.props.class).includes('image-preview'),
    )!;
    assert.ok(overlay);
    assert.equal(overlay.props.role, 'dialog');
    const close = descendants(body).find(
      (node) => node.type === 'button' && node.props['aria-label'] === 'Close image preview',
    )!;
    assert.ok(close);
    (close.props.onClick as (event: unknown) => void)({
      target: close,
      currentTarget: close,
      preventDefault: () => {},
      stopPropagation: () => {},
    });
    assert.equal(closed, 1);
    const click = overlay.props.onClick as (event: unknown) => void;
    click({ target: overlay, currentTarget: overlay });
    assert.equal(closed, 2);
    assert.equal(listeners.length, 1);
    listeners[0]!({
      key: 'Escape',
      preventDefault: () => {},
      stopPropagation: () => {},
    });
    assert.equal(closed, 3);
  } finally {
    app.unmount();
    if (previousDocument === undefined) delete (globalThis as Record<string, unknown>).document;
    else (globalThis as Record<string, unknown>).document = previousDocument;
    if (previousWindow === undefined) delete (globalThis as Record<string, unknown>).window;
    else (globalThis as Record<string, unknown>).window = previousWindow;
  }
});

test('agent package HTTP requests use the WS origin, POST headers, raw files and JSON errors', async () => {
  assert.equal(agentPackageOrigin('ws://127.0.0.1:3939/ws'), 'http://127.0.0.1:3939');
  assert.equal(agentPackageOrigin('wss://example.test/ws'), 'https://example.test');
  assert.equal(agentPackageOrigin('http://example.test/ws'), null);
  assert.equal(agentPackageFileName('My / Agent?.mga'), 'My - Agent.mga');
  assert.equal(agentPackageFileName('  '), 'agent.mga');
  assert.equal(
    parseAgentPackageInfo({ format: 'margatroid-agent', version: 1, driver: 'driver:a/b:c' })?.driver,
    'driver:a/b:c',
  );
  assert.equal(parseAgentPackageInfo({ format: 'other', version: 1, driver: 'driver:a/b:c' }), null);
  assert.equal(parseAgentPackageInfo({ format: 'margatroid-agent', version: 2, driver: 'd' }), null);
  assert.deepEqual(
    parseAgentPackageImportResult({ agent_id: 'id-1', node_name: 'abc' }),
    { agent_id: 'id-1', node_name: 'abc' },
  );
  assert.equal(parseAgentPackageImportResult({ agent_id: '', node_name: 'abc' }), null);
  assert.equal(
    findAgentPackageDriver(
      [
        {
          address: 'driver:margatroid/assistant:dev',
          type: 'driver',
          scope: 'margatroid',
          name: 'assistant',
          tag: 'dev',
          path: '/driver',
          tool_path: '/driver/main.lua',
        },
        {
          address: 'driver:margatroid/missing:dev',
          type: 'driver',
          scope: 'margatroid',
          name: 'missing',
          tag: 'dev',
          path: '/missing',
          tool_path: null,
        },
      ],
      'driver:margatroid/assistant:dev',
    )?.tool_path,
    '/driver/main.lua',
  );
  assert.equal(findAgentPackageDriver([], 'driver:margatroid/assistant:dev'), null);
  assert.equal(importedAgentStartFailure(new Error('queue full')), 'Agent imported, but start failed: queue full');

  const file = new File(['package-bytes'], 'demo.mga', { type: 'application/octet-stream' });
  const calls: { url: string; init: RequestInit }[] = [];
  let respond: () => Response = () => new Response();
  const originalFetch = globalThis.fetch;
  globalThis.fetch = (async (input: RequestInfo | URL, init?: RequestInit) => {
    calls.push({ url: String(input), init: init ?? {} });
    return respond();
  }) as typeof fetch;
  try {
    respond = () =>
      new Response(
        JSON.stringify({
          format: 'margatroid-agent',
          version: 1,
          driver: 'driver:margatroid/assistant:dev',
        }),
        { status: 200 },
      );
    assert.deepEqual(await inspectAgentPackage('ws://127.0.0.1:3939/ws', file), {
      format: 'margatroid-agent',
      version: 1,
      driver: 'driver:margatroid/assistant:dev',
    });
    assert.equal(calls[0]!.url, 'http://127.0.0.1:3939/agent-package/inspect');
    assert.equal(calls[0]!.init.method, 'POST');
    assert.equal(calls[0]!.init.body, file);
    assert.equal((calls[0]!.init.headers as Record<string, string>)[AGENT_PACKAGE_HEADER], '1');
    assert.equal(
      (calls[0]!.init.headers as Record<string, string>)['Content-Type'],
      'application/octet-stream',
    );

    respond = () =>
      new Response(JSON.stringify({ agent_id: 'imported-1', node_name: 'assistant-2' }), {
        status: 200,
      });
    assert.deepEqual(
      await importAgentPackage(
        'ws://127.0.0.1:3939/ws',
        { workspace: '/demo', nodeName: 'assistant-2', alias: 'My Assistant', path: 'sub' },
        file,
      ),
      { agent_id: 'imported-1', node_name: 'assistant-2' },
    );
    assert.equal(
      calls[1]!.url,
      'http://127.0.0.1:3939/agent-package/import?workspace=%2Fdemo&node_name=assistant-2&alias=My+Assistant&path=sub',
    );
    assert.equal(calls[1]!.init.body, file);
    assert.equal((calls[1]!.init.headers as Record<string, string>)[AGENT_PACKAGE_HEADER], '1');

    respond = () =>
      new Response(JSON.stringify({ agent_id: 'imported-2', node_name: 'abc' }), { status: 200 });
    await assert.rejects(
      () => importAgentPackage('/wrong', { workspace: '/demo', nodeName: 'abc' }, file),
      (error: unknown) => error instanceof AgentPackageError,
    );
    await importAgentPackage('ws://127.0.0.1:3939/ws', { workspace: '/demo', nodeName: 'abc' }, file);
    assert.equal(
      calls[2]!.url,
      'http://127.0.0.1:3939/agent-package/import?workspace=%2Fdemo&node_name=abc&path=.',
    );

    respond = () => new Response(new Uint8Array([1, 2, 3]), { status: 200 });
    const exported = await fetchAgentPackageExport('wss://example.test/ws', {
      workspace: '/demo',
      agentId: 'agent-1',
    });
    assert.equal(
      calls[3]!.url,
      'https://example.test/agent-package/export?workspace=%2Fdemo&agent_id=agent-1',
    );
    assert.equal(calls[3]!.init.method, 'POST');
    assert.equal((calls[3]!.init.headers as Record<string, string>)[AGENT_PACKAGE_HEADER], '1');
    assert.equal('Content-Type' in (calls[3]!.init.headers as Record<string, string>), false);
    assert.deepEqual([...new Uint8Array(await exported.arrayBuffer())], [1, 2, 3]);

    respond = () => new Response(JSON.stringify({ error: 'package is not valid' }), { status: 400 });
    await assert.rejects(
      () => inspectAgentPackage('ws://127.0.0.1:3939/ws', file),
      (error: unknown) =>
        error instanceof AgentPackageError && error.message === 'package is not valid',
    );
    await assert.rejects(
      () =>
        importAgentPackage('ws://127.0.0.1:3939/ws', { workspace: '/demo', nodeName: 'abc' }, file),
      (error: unknown) => error instanceof AgentPackageError && error.message === 'package is not valid',
    );
    respond = () => new Response(JSON.stringify({ error: 'export denied' }), { status: 403 });
    await assert.rejects(
      () =>
        fetchAgentPackageExport('ws://127.0.0.1:3939/ws', {
          workspace: '/demo',
          agentId: 'agent-1',
        }),
      (error: unknown) => error instanceof AgentPackageError && error.message === 'export denied',
    );
  } finally {
    globalThis.fetch = originalFetch;
  }
});

test('agent package export streams into the chosen file and cancels cleanly', async () => {
  const originalFetch = globalThis.fetch;
  const originalWindow = (globalThis as Record<string, unknown>).window;
  const chunks: number[][] = [];
  let closed = false;
  let fetched = 0;
  globalThis.fetch = (async () => {
    fetched += 1;
    return new Response(
      new ReadableStream({
        start(controller) {
          controller.enqueue(new Uint8Array([1, 2]));
          controller.enqueue(new Uint8Array([3]));
          controller.close();
        },
      }),
    );
  }) as typeof fetch;
  (globalThis as Record<string, unknown>).window = {
    showSaveFilePicker: async (options: { suggestedName?: string }) => {
      assert.equal(options.suggestedName, 'agent.mga');
      return {
        createWritable: async () => ({
          write: async (chunk: Uint8Array) => {
            chunks.push([...chunk]);
          },
          close: async () => {
            closed = true;
          },
          abort: async () => {},
        }),
      };
    },
  };
  try {
    assert.equal(
      await exportAgentPackage({
        endpoint: 'ws://127.0.0.1:3939/ws',
        workspace: '/demo',
        agentId: 'agent-1',
        fileName: 'agent.mga',
      }),
      'file',
    );
    assert.deepEqual(chunks, [[1, 2], [3]]);
    assert.equal(closed, true);
    assert.equal(fetched, 1);

    (globalThis as Record<string, unknown>).window = {
      showSaveFilePicker: async () => {
        throw Object.assign(new Error('cancelled'), { name: 'AbortError' });
      },
    };
    assert.equal(
      await exportAgentPackage({
        endpoint: 'ws://127.0.0.1:3939/ws',
        workspace: '/demo',
        agentId: 'agent-1',
        fileName: 'agent.mga',
      }),
      'cancelled',
    );
    assert.equal(fetched, 1);

    const originalDocument = (globalThis as Record<string, unknown>).document;
    const originalCreateObjectURL = URL.createObjectURL;
    const originalRevokeObjectURL = URL.revokeObjectURL;
    let downloaded = '';
    let linked = '';
    let clicked = false;
    let appended = false;
    (globalThis as Record<string, unknown>).window = {};
    (globalThis as Record<string, unknown>).document = {
      createElement: () => ({
        style: {},
        set href(value: string) {
          linked = value;
        },
        set download(value: string) {
          downloaded = value;
        },
        click: () => {
          clicked = true;
        },
        remove: () => {},
      }),
      body: {
        appendChild: () => {
          appended = true;
        },
      },
    };
    URL.createObjectURL = () => 'blob:package';
    URL.revokeObjectURL = () => {};
    globalThis.fetch = (async () => new Response(new Uint8Array([4, 5]))) as typeof fetch;
    try {
      assert.equal(
        await exportAgentPackage({
          endpoint: 'ws://127.0.0.1:3939/ws',
          workspace: '/demo',
          agentId: 'agent-1',
          fileName: 'agent.mga',
        }),
        'download',
      );
      assert.equal(appended, true);
      assert.equal(clicked, true);
      assert.equal(linked, 'blob:package');
      assert.equal(downloaded, 'agent.mga');
      await new Promise((resolve) => setTimeout(resolve, 5));
    } finally {
      URL.createObjectURL = originalCreateObjectURL;
      URL.revokeObjectURL = originalRevokeObjectURL;
      if (originalDocument === undefined) delete (globalThis as Record<string, unknown>).document;
      else (globalThis as Record<string, unknown>).document = originalDocument;
    }
  } finally {
    globalThis.fetch = originalFetch;
    if (originalWindow === undefined) delete (globalThis as Record<string, unknown>).window;
    else (globalThis as Record<string, unknown>).window = originalWindow;
  }
});

test('Driver UI documents inline entry assets and inject the selected agent', async () => {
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

test('images keep wire-only metadata and reject unsupported formats or excessive budgets', async () => {
  const image = { media_type: 'image/png', data: 'iVBORw0KGgo=', name: 'private.png', size: 8 };
  assert.deepEqual(wireMedia([image]), [{ media_type: image.media_type, data: image.data }]);
  assert.equal(imageMediaType(new Uint8Array([137, 80, 78, 71, 13, 10, 26, 10])), 'image/png');
  assert.equal(imageMediaType(new TextEncoder().encode('<svg/>')), null);
  wireMedia(Array(8).fill(image));
  assert.throws(() => wireMedia(Array(9).fill(image)), /8 attachments/);
  await assert.rejects(
    importMedia(new File(['<svg/>'], 'fake.png', { type: 'image/png' })),
    /PNG, JPEG, GIF or WebP/,
  );
  assert.equal(isAgentMessage({ type: 'user', content: '', data: [{ media_type: 'image/svg+xml', data: 'abcd' }] }), false);
});

test('media and tool formatting retain structured data', async () => {
  const image = { media_type: 'image/png', data: 'YWJj', local: 'not wire' };
  assert.deepEqual(wireMedia([image]), [{ media_type: image.media_type, data: image.data }]);
  assert.throws(() => wireMedia(Array(9).fill(image)), /8/);
  assert.ok(formatToolPayload({ hello: 'world' }).includes('hello'));
});

/* ------------------------------------------------------------------ */
/* Protocol parsing                                                    */
/* ------------------------------------------------------------------ */


/* ------------------------------------------------------------------ */
/* Message and server contract parsing                                */
/* ------------------------------------------------------------------ */

test('standard AgentMessage accepts four types and rejects legacy shapes', async () => {
  assert.equal(isAgentMessage({ type: 'system', content: 'rules' }), true);
  assert.equal(isAgentMessage({ type: 'user', content: 'hi', data: [] }), true);
  assert.equal(isAgentMessage(assistant('answer', 'gen-1')), true);
  assert.equal(
    isAgentMessage({
      type: 'tool_call',
      tool_call_id: 'call-1',
      tool_name: 'read_file',
      content: 'ok',
      failed: false,
      data: [],
    }),
    true,
  );
  for (const invalid of [
    { type: 'assistant', content: 'a', tool_calls: [], sequence: 1 },
    { type: 'assistant', content: 'a', tool_calls: [], sequence: null },
    { type: 'assistant', content: 'a', tag: null },
    { type: 'system', content: 's', extension: null },
    { type: 'system', content: 's', extension: 'opaque' },
    { type: 'error', message: 'failed' },
    { type: 'tag', tag: {} },
    { type: 'inject', messages: [] },
    { type: 'compact', content: 'old' },
    { type: 'assistant', content: 'a', stop_reason: 'cancelled' },
    { type: 'assistant', content: 'a', stop_reason: 'retry' },
  ])
    assert.equal(isAgentMessage(invalid), false);
  const tagged = { type: 'assistant', content: 'a', tag: { token: 'g', compact: {} } };
  assert.equal(isRequestAgentMessage(tagged), true);
  assert.equal(isBasicAgentMessage(tagged), true);
});

test('server parser enforces operation results, block sync, driver notify and stream rules', async () => {
  const op = (type: string, data: unknown) => parseServerMessage(JSON.stringify({ type, id: 'op-1', success: true, data }));
  assert.ok(op('agent.driver.send.result', true));
  assert.equal(op('agent.driver.send.result', false), null);
  assert.ok(
    parseServerMessage(
      '{"type":"agent.block.sync","address":"/demo/assistant","revision":18446744073709551615}',
    ),
  );
  assert.equal(parseServerMessage(JSON.stringify({ type: 'agent.block.sync', address, revision: -1 })), null);
  assert.equal(
    parseServerMessage(JSON.stringify({ type: 'agent.block.sync', address, revision: 8, block: 'recent' })),
    null,
  );
  const notify = parseServerMessage(
    JSON.stringify({ type: 'agent.driver.notify', address, value: { type: 'error', message: 'HTTP 413' } }),
  );
  assert.ok(notify);
  assert.equal(parseServerMessage(JSON.stringify({ type: 'agent.driver.notify', address })), null);

  const fullWire = {
    type: 'agent.message.full.sync',
    address,
    turn: null,
    generation: 'gen-1',
    tag: null,
    message: { type: 'assistant', request_id: 'gen-1', content: 'hi', tool_calls: [] },
  };
  assert.ok(parseServerMessage(JSON.stringify(fullWire)));
  assert.ok(
    parseServerMessage(
      JSON.stringify({ ...fullWire, message: { ...fullWire.message, created_at_ms: 1780000000000 } }),
    ),
  );
  assert.ok(
    parseServerMessage(
      JSON.stringify({ ...fullWire, message: { ...fullWire.message, created_at_ms: null } }),
    ),
  );
  assert.ok(
    parseServerMessage(
      JSON.stringify({ ...fullWire, message: { ...fullWire.message, created_at_ms: 0 } }),
    ),
  );
  for (const created_at_ms of [-1, 1.5, '1', true, Number.MAX_SAFE_INTEGER + 1]) {
    assert.equal(
      parseServerMessage(
        JSON.stringify({ ...fullWire, message: { ...fullWire.message, created_at_ms } }),
      ),
      null,
    );
  }
  const typedMessages = [
    { type: 'system', content: 'system' },
    { type: 'user', content: 'user', data: [] },
    { type: 'assistant', content: 'assistant', tool_calls: [] },
    {
      type: 'tool_call',
      tool_call_id: 'call-1',
      tool_name: 'read_file',
      content: 'result',
      failed: false,
    },
  ];
  for (const message of typedMessages) {
    assert.equal(isBasicAgentMessage({ ...message, created_at_ms: 1780000000000 }), true);
    assert.equal(isBasicAgentMessage({ ...message, created_at_ms: null }), true);
    assert.equal(isBasicAgentMessage(message), true);
    for (const created_at_ms of [-1, 1.5, '1', Number.MAX_SAFE_INTEGER + 1])
      assert.equal(isBasicAgentMessage({ ...message, created_at_ms }), false);
  }
  assert.ok(
    parseServerMessage(
      JSON.stringify({
        type: 'agent.evaluate.result',
        id: 'op-1',
        success: true,
        data: [{ type: 'user', content: 'timed', data: [], created_at_ms: 1780000000000 }],
      }),
    ),
  );
  assert.equal(
    parseServerMessage(JSON.stringify({ ...fullWire, generation: null })),
    null,
  );
  assert.equal(
    parseServerMessage(JSON.stringify({ ...fullWire, history_sequence: null })),
    null,
  );
  assert.equal(
    parseServerMessage(JSON.stringify({ ...fullWire, error: null })),
    null,
  );
  assert.equal(
    parseServerMessage(
      JSON.stringify({ ...fullWire, tag: { token: 'g' }, message: { ...fullWire.message, tag: { token: 'x' } } }),
    ),
    null,
  );
  assert.ok(
    parseServerMessage(
      JSON.stringify({
        ...fullWire,
        tag: { token: 'g', extra: [null, { media_type: 12 }] },
        message: { ...fullWire.message, tag: { token: 'g', extra: [null, { media_type: 12 }] } },
      }),
    ),
  );
  assert.equal(
    parseServerMessage(JSON.stringify({ ...fullWire, message: { type: 'user', content: 'no' } })),
    null,
  );
  assert.equal(
    parseServerMessage(
      JSON.stringify({ ...fullWire, message: { ...fullWire.message, sequence: null } }),
    ),
    null,
  );

  const chunkWire = {
    type: 'agent.message.chunk.sync',
    address,
    turn: null,
    tag: null,
    generation: 'gen-1',
    sequence: 1,
    content: 'x',
    reasoning: '',
  };
  const parsedChunk = parseServerMessage(
    '{"type":"agent.message.chunk.sync","address":"/demo/assistant","turn":null,"tag":null,"generation":"gen-1","sequence":18446744073709551615,"content":"x","reasoning":""}',
  ) as { sequence?: bigint } | null;
  assert.equal(parsedChunk?.sequence, 18446744073709551615n);
  assert.ok(parseServerMessage(JSON.stringify(chunkWire)));
  assert.equal(parseServerMessage(JSON.stringify({ ...chunkWire, sequence: 0 })), null);
  assert.equal(parseServerMessage(JSON.stringify({ ...chunkWire, content: '', reasoning: '' })), null);
  assert.equal(parseServerMessage(JSON.stringify({ ...chunkWire, tag: 'bad' })), null);
  assert.equal(parseServerMessage(JSON.stringify({ ...chunkWire, unknown_field: true })), null);

  const invalidMessage = (data: unknown) =>
    parseServerMessage(
      JSON.stringify({ type: 'agent.evaluate.result', id: 'ev-1', success: true, data }),
    );
  assert.ok(invalidMessage([assistant('answer')]));
  for (const [bad] of [
    [[{ type: 'tag', tag: {} }]],
    [[{ type: 'assistant', content: 'a', tag: null }]],
    [[{ type: 'assistant', content: 'a', tool_calls: [], sequence: 1 }]],
    [[{ type: 'compact', content: 'old' }]],
    [[{ type: 'inject', messages: [] }]],
  ])
    assert.equal(invalidMessage(bad), null);
  assert.equal(
    parseServerMessage(
      JSON.stringify({
        type: 'agent.block.read.result',
        id: 'read-1',
        success: true,
        data: { messages: [{ type: 'user', content: 'x' }], revision: 'A'.repeat(64) },
      }),
    ),
    null,
  );
  assert.equal(
    parseServerMessage(
      JSON.stringify({
        type: 'agent.block.read.result',
        id: 'read-1',
        success: true,
        data: { messages: [{ type: 'user', content: 'x' }], revision: 'a'.repeat(64) },
      }),
    )?.type,
    'agent.block.read.result',
  );
  assert.equal(
    parseServerMessage(
      JSON.stringify({
        type: 'agent.block.snapshots.result',
        id: 'snap-1',
        success: true,
        data: { timeline: { snapshot_id: 0 }, snapshots: [{ snapshot_id: 1 }] },
      }),
    )?.type,
    'agent.block.snapshots.result',
  );
  assert.equal(
    parseServerMessage(
      JSON.stringify({ type: 'agent.block.snapshots.result', id: 'snap-1', success: true, data: false }),
    ),
    null,
  );
});

test('agent collection parser requires sync_payload and rejects stale shapes', async () => {
  const raw = JSON.parse(JSON.stringify(agent));
  const validRes = parseServerMessage(
    JSON.stringify({ type: 'agent.res', id: 'list-1', success: true, agents: [raw] }),
  );
  assert.ok(validRes);
  const legacy = { ...raw, sandboxes: raw.wrappers, sandbox: raw.wrapper };
  delete legacy.wrappers;
  delete legacy.wrapper;
  assert.equal(
    parseServerMessage(JSON.stringify({ type: 'agent.res', id: 'legacy', success: true, agents: [legacy] })),
    null,
  );
  assert.equal(
    parseServerMessage(JSON.stringify({ type: 'agent.sync', agents: [{ ...raw, sandbox: raw.wrapper }] })),
    null,
  );
  assert.equal(
    parseServerMessage(JSON.stringify({ type: 'agent.sync', agents: [{ ...raw, sandboxes: raw.wrappers }] })),
    null,
  );
  const noPayload = { ...raw };
  delete noPayload.sync_payload;
  assert.equal(
    parseServerMessage(JSON.stringify({ type: 'agent.res', id: 'list-1', success: true, agents: [noPayload] })),
    null,
  );
  assert.equal(
    parseServerMessage(
      JSON.stringify({ type: 'agent.sync', agents: [{ ...raw, status: 'ready' }] }),
    ),
    null,
  );
  assert.equal(
    parseServerMessage(JSON.stringify({ type: 'agent.sync', agents: [{ ...raw, creator: null }] })),
    null,
  );
  assert.equal(
    parseServerMessage(
      JSON.stringify({ type: 'agent.sync', agents: [{ ...raw, sync_payload: { phase: 'idle' } }] }),
    )?.type,
    'agent.sync',
  );
  assert.equal(
    parseServerMessage(JSON.stringify({ type: 'agent.history.res', id: 'old', success: true, address, records: [] })),
    null,
  );
  assert.equal(parseServerMessage(JSON.stringify({ type: 'agent.wake.result', id: 'wake', success: true, data: true })), null);
  assert.equal(
    parseServerMessage(
      JSON.stringify({
        type: 'agent.mcl.res',
        id: 'mcl-1',
        address,
        success: true,
        records: [],
        next_before_sequence: null,
        next_after_sequence: null,
      }),
    ),
    null,
  );
  assert.equal(
    parseServerMessage(JSON.stringify({ type: 'agent.mcl.sync', address, records: [] })),
    null,
  );
});

test('usage messages keep u64 counts and i64 revisions lossless', async () => {
  const res = parseServerMessage(
    '{"type":"agent.usage.res","id":"usage-001","success":true,"address":"/demo/coder","revision":9223372036854775807,"usage":{"input_tokens":18446744073709551615,"output_tokens":18446744073709551614,"cache_hit_tokens":9223372036854775808,"cache_reported_input_tokens":18446744073709551615,"inference_count":4294967296}}',
  );
  assert.ok(res && 'usage' in res);
  assert.equal(res.revision, 9223372036854775807n);
  assert.equal(res.usage.input_tokens, 18446744073709551615n);
  assert.equal(res.usage.cache_hit_tokens, 9223372036854775808n);
  const sync = parseServerMessage(
    '{"type":"agent.usage.sync","address":"/demo/coder","revision":0,"usage":{"input_tokens":0,"output_tokens":0,"cache_hit_tokens":0,"cache_reported_input_tokens":0,"inference_count":0}}',
  );
  assert.ok(sync && 'revision' in sync);
  assert.equal(sync.revision, 0n);
  assert.equal(
    parseServerMessage(
      '{"type":"agent.usage.sync","address":"/demo/coder","revision":0,"usage":{"input_tokens":1,"output_tokens":0,"cache_hit_tokens":0,"cache_reported_input_tokens":0,"inference_count":0}}',
    ),
    null,
  );
});

test('registration queries Workspace and active Agents without history or global state', async () => {
  const e = await setup();
  try {
    assert.ok(e.sent.some((x) => x.type === 'workspace.req'));
    assert.ok(e.sent.some((x) => x.type === 'agent.req'));
    assert.ok(!e.sent.some((x) => x.type === 'agent.history.req'));
    assert.ok(!e.sent.some((x) => x.type === 'agent.history.sync'));
    assert.ok(e.initialEvaluate);
    assert.equal(
      e.initialEvaluate?.message.expression,
      '(history + compact + recent)[len-50:len]',
    );
    assert.equal(e.store.visibleMessages.length, 0);
  } finally {
    e.cleanup();
  }
});

test('refreshWorkspaceState requeries workspace and active Agent lists', async () => {
  const e = await setup();
  try {
    const mark = e.sent.length;
    e.store.refreshWorkspaceState();
    const sent = e.sent.slice(mark);
    assert.equal(sent.filter((wire) => wire.type === 'workspace.req').length, 1);
    assert.equal(sent.filter((wire) => wire.type === 'agent.req').length, 1);
  } finally {
    e.cleanup();
  }
});

test('workspace snapshots, selection and sidebar use aliases and registration categories', async () => {
  const e = await setup();
  try {
    assert.equal(e.store.workspaces[0]?.name, 'Demo');
    assert.equal(e.store.selectedAgent, address);
    assert.equal(e.store.sidebarTree.workspaces[0]?.agents[0]?.name, 'Assistant');
    assert.equal(e.store.sidebarTree.workspaces[0]?.agents[0]?.category, 'normal');
    assert.equal(e.store.sidebarTree.workspaces[0]?.agents[0]?.creator?.task_id, 'task:driver-1');
  } finally {
    e.cleanup();
  }
});

test('agent.sync replaces the full active collection and status stays independent of turn', async () => {
  const e = await setup();
  try {
    e.receive({ type: 'agent.turn.sync', address, turn: 'turn-9' });
    assert.equal(e.store.selectedAgentState?.turn, 'turn-9');
    e.receive({ type: 'agent.sync', agents: [{ ...agent, status: 'closing', sync_payload: { phase: 'failed' } }] });
    assert.equal(e.store.activeAgentInfos.length, 1);
    assert.equal(e.store.selectedAgentState?.status, 'closing');
    assert.equal(e.store.selectedAgentState?.turn, 'turn-9');
    assert.equal(syncPayloadLabel(e.store.selectedAgentState?.sync_payload), 'Driver failed');
  } finally {
    e.cleanup();
  }
});

/* ------------------------------------------------------------------ */
/* Block-backed memory view and streaming                             */
/* ------------------------------------------------------------------ */

test('evaluate replaces the view in order and preserves duplicate inputs', async () => {
  const e = await setup();
  try {
    const block = e.store.refreshAgentView();
    const wire = e.sent.at(-1)!;
    assert.equal(wire.type, 'agent.evaluate');
    e.receive(evaluateReply(wire.id, [user('same'), user('same'), assistant('answer', 'gen-a')]));
    await block;
    assert.equal(e.store.visibleMessages.length, 3);
    assert.equal(e.store.visibleMessages[0]?.content, 'same');
    assert.equal(e.store.visibleMessages[1]?.content, 'same');
    assert.notEqual(e.store.visibleMessages[0]?.key, e.store.visibleMessages[1]?.key);
    assert.equal(e.store.visibleMessages[2]?.content, 'answer');
  } finally {
    e.cleanup();
  }
});

test('block.sync re-evaluates and discards a stale in-flight read', async () => {
  const e = await setup();
  try {
    const first = e.store.refreshAgentView();
    const oldWire = e.sent.at(-1)!;
    e.receive(blockSync(4));
    // The in-flight read returns stale data and triggers one more evaluate.
    e.receive(evaluateReply(oldWire.id, [user('stale')]));
    await first;
    const nextWire = [...e.sent].reverse().find((x) => x.type === 'agent.evaluate')!;
    assert.notEqual(nextWire.id, oldWire.id);
    e.receive(evaluateReply(nextWire.id, [user('fresh')]));
    await e.tick();
    assert.deepEqual(e.store.visibleMessages.map((m) => m.content), ['fresh']);
  } finally {
    e.cleanup();
  }
});

test('following pauses on upward input and resumes only on returning near the bottom', () => {
  assert.equal(followsScroll(true, -1, 1), false);
  assert.equal(followsScroll(false, 0, 0), false);
  assert.equal(followsScroll(false, 2, 81), false);
  assert.equal(followsScroll(false, 2, 80), true);
  assert.equal(followsScroll(true, 0, 200), true);
});

test('reading position uses a surviving row even if a window slides and grows at both ends', () => {
  const row = (top: number) => ({ top, getBoundingClientRect() { return { top: this.top, bottom: this.top + 40 }; } });
  const a = row(-5), b = row(35), c = row(75);
  const rows = [a, b, c];
  const list = {
    scrollTop: 250, getBoundingClientRect: () => ({ top: 0, bottom: 100 }),
    querySelectorAll: () => rows, contains: (item: typeof a) => rows.includes(item),
  };
  const restore = readingAnchor(list as unknown as HTMLElement);
  rows.shift();
  b.top += 90;
  c.top += 90;
  rows.push(row(205));
  restore();
  assert.equal(list.scrollTop, 340);
});

test('Processing yields its transcript slot to thinking, text, tools and compaction', async () => {
  const e = await setup();
  try {
    const label = (phase: string, turn = true) =>
      conversationStatus({ phase }, turn, e.store.visibleMessages.at(-1));
    assert.equal(label('idle', false), '');
    assert.equal(label('idle', true), '');
    assert.equal(label('inference'), 'Processing');
    e.receive(chunk(1, '', 'reasoning', 'live'));
    assert.equal(label('inference'), '');
    e.receive(chunk(2, 'answer', '', 'live'));
    assert.equal(label('inference'), '');
    assert.equal(label('retry'), 'Retrying');
    assert.equal(
      conversationStatus({ phase: 'retry', attempt: 2, total: 5, delay_ms: 5000 }, true),
      'Retrying 2/5',
    );
    const call = { ...assistant('', 'live'), stop_reason: 'tool_calls' as const,
      tool_calls: [{ id: 'call', tool_name: 'read', arguments: '{}' }] };
    e.receive(full('live', '', null, call));
    assert.equal(label('toolcall'), '');
    assert.equal(label('inference'), '');
    e.receive(blockSync(1));
    e.answerEvaluate([call, { type: 'tool_call', tool_call_id: 'call', tool_name: 'read',
      content: 'done', failed: false, data: [] }]);
    await e.tick();
    assert.equal(label('toolcall'), '');
    assert.equal(label('inference'), 'Processing');
    assert.equal(label('compact', false), 'Compacting');
    assert.equal(label('failed'), '');
    assert.equal(conversationStatus({ phase: 'inference' }, false), '');
    assert.equal(conversationStatus({ phase: 'toolcall' }, false), '');
    assert.equal(
      conversationStatus({ phase: 'retry', attempt: 2, total: 5, delay_ms: 5000 }, false),
      'Retrying 2/5',
    );
    assert.equal(conversationStatus({ phase: 'compact' }, false), 'Compacting');
  } finally {
    e.cleanup();
  }
});

test('message timestamps use only top-level created_at_ms, never tags or view load time', async () => {
  const e = await setup();
  try {
    const first = 1780000000100;
    const second = 1780000000200;
    const tagOnly = { created_at_ms: 1780000009999 };
    const rows = [
      user('old'),
      { ...user('timed'), created_at_ms: first },
      { ...partialAssistant('tool_calls'), request_id: 'r1', created_at_ms: second },
      { ...assistant('null time', 'r2'), created_at_ms: null },
      { ...assistant('tag only', 'r3'), tag: tagOnly },
      { ...user('zero'), created_at_ms: 0 },
    ];
    await loadMemoryMessages(e, rows);
    assert.deepEqual(
      e.store.visibleMessages.map((message) => message.timestamp),
      [0, first, second, 0, 0, 0],
    );
    // Existing tags are retained verbatim and never interpreted as time.
    assert.deepEqual(e.store.visibleMessages[4]?.payload?.tag, tagOnly);

    const refreshed = [
      user('old'),
      { ...user('timed'), created_at_ms: first + 5 },
      { ...partialAssistant('tool_calls'), request_id: 'r1', created_at_ms: null },
      { ...assistant('null time', 'r2') },
      { ...assistant('tag only', 'r3'), tag: tagOnly },
      { ...user('zero'), created_at_ms: null },
    ];
    await loadMemoryMessages(e, refreshed);
    assert.deepEqual(
      e.store.visibleMessages.map((message) => message.timestamp),
      [0, first + 5, 0, 0, 0, 0],
    );
    assert.deepEqual(e.store.visibleMessages[4]?.payload?.tag, tagOnly);
  } finally {
    e.cleanup();
  }
});

test('temporary full does not invent time; persisted page displays its own created_at_ms', async () => {
  const e = await setup();
  try {
    e.receive(chunk(1, 'begin', '', 'gen-live'));
    e.receive(full('gen-live', 'done'));
    assert.equal(e.store.visibleMessages[0]?.timestamp, 0);

    const hostTime = 1780000000456;
    e.receive(chunk(1, 'second', '', 'gen-timed'));
    e.receive(
      full('gen-timed', 'done2', null, {
        ...assistant('done2', 'gen-timed'),
        created_at_ms: hostTime,
      }),
    );
    assert.equal(e.store.visibleMessages.find((message) => message.id === 'gen-timed')?.timestamp, hostTime);

    await loadMemoryMessages(e, [
      { ...assistant('done', 'gen-live'), created_at_ms: 1780000000500 },
      { ...assistant('done2', 'gen-timed'), created_at_ms: hostTime },
    ]);
    assert.equal(e.store.visibleMessages.length, 2);
    assert.equal(e.store.visibleMessages[0]?.timestamp, 1780000000500);
    assert.equal(e.store.visibleMessages[1]?.timestamp, hostTime);

    await loadMemoryMessages(e, [assistant('untimed', 'gen-live')]);
    assert.equal(e.store.visibleMessages[0]?.timestamp, 0);
  } finally {
    e.cleanup();
  }
});

test('live streams keep monotonic ordering without using receipt time as message time', async () => {
  const e = await setup();
  try {
    e.receive(chunk(1, 'first', '', 'gen-a'));
    e.receive(chunk(1, 'second', '', 'gen-b'));
    assert.deepEqual(
      e.store.visibleMessages.map((message) => message.id),
      ['gen-a', 'gen-b'],
    );
    e.receive(chunk(2, 'first more', '', 'gen-a'));
    assert.deepEqual(
      e.store.visibleMessages.map((message) => message.id),
      ['gen-a', 'gen-b'],
    );
    assert.ok(e.store.visibleMessages.every((message) => message.timestamp === 0));
  } finally {
    e.cleanup();
  }
});

test('folded tool results stay in their own batch when the call id repeats', async () => {
  const e = await setup();
  try {
    const call = { type: 'assistant', tool_calls: [{ id: 'x', tool_name: 'read', arguments: '{}' }] };
    const result = (content: string, failed: boolean) => ({
      type: 'tool_call', tool_call_id: 'x', tool_name: 'read', content, failed,
    });
    await loadMemoryMessages(e, [result('orphan', false), call, result('first', true),
      assistant('boundary', 'b'), call, result('second', false)]);
    const entries = e.store.visibleMessages;
    assert.equal(entries.length, 4);
    assert.equal(entries[0].content, 'orphan');
    assert.equal(entries[1].toolResults.get('x').content, 'first');
    assert.equal(entries[1].toolResults.get('x').failed, true);
    assert.equal(entries[3].toolResults.get('x').content, 'second');
    assert.equal(entries[3].toolResults.get('x').failed, false);
  } finally { e.cleanup(); }
});

test('thinking previews follow stream sentences and return to the first sentence when finished', () => {
  const text = '  开始检查。\r\nVersion 1.2 is ready! 还在继续';
  assert.equal(thinkingPreview(text, true), '还在继续');
  assert.equal(thinkingPreview(text, false), '开始检查。');
  assert.equal(thinkingPreview('First. Second?!', true), 'Second?!');
  assert.equal(thinkingPreview('First. Second?!', false), 'First.');
  assert.equal(thinkingPreview('\n  ', true), '');
});

test('tool batches fold across turns without folding the answer, its metadata or new body', async () => {
  const e = await setup();
  try {
    const request = (id: string, content: string) => ({
      type: 'assistant', request_id: `r${id}`, content, stop_reason: 'tool_calls',
      tool_calls: [{ id, tool_name: 'read', arguments: `{"path":"file-${id}"}` }],
    });
    const result = (id: string) => ({
      type: 'tool_call', tool_call_id: id, tool_name: 'read', content: `result-${id}`, failed: false,
    });
    const history = [user('hello'), request('1', 'visible'), result('1'),
      { ...request('2', ''), reasoning: 'Start. End.' }, result('2')];
    await loadMemoryMessages(e, history);
    const nodes = () => buildConversationDisplay(e.store.visibleMessages).nodes;
    const first = nodes();
    assert.deepEqual(first.map((row) => row.kind), ['content', 'meta', 'content', 'collapsed']);
    const tail = first.at(-1)!;
    assert.equal(tail.group.toolCount, 2);
    assert.match(collapsedGroupSummary(tail.group), /file-2/);
    assert.deepEqual(tail.group.rows.map((r) => r.kind), ['tool', 'thinking', 'tool']);
    assert.equal(tail.group.rows[0].message.toolResults.get('1').content, 'result-1');
    e.receive(chunk(1, '', 'First. Latest.', 'r3'));
    const stream = nodes().at(-1)!;
    assert.equal(stream.key, tail.key);
    assert.equal(stream.group.preview.kind, 'thinking');
    assert.match(stream.group.preview.text, /Latest/);
    e.receive(chunk(2, 'reply', 'First. Latest.', 'r3'));
    assert.equal(nodes().find((row) => row.key === tail.key)?.group.preview, null);
    assert.equal(nodes().at(-1)?.kind, 'content');
    e.receive(full('r3', 'reply'));
    const final = nodes();
    assert.equal(final.at(-1)?.kind, 'meta');
    assert.equal(final.at(-2)?.message.content, 'reply');
    assert.equal(collapsedGroupSummary(final.find((row) => row.key === tail.key)!.group), '2 tool calls');
    await loadMemoryMessages(e, [...history, assistant('reply', 'r3'), user('new')]);
    assert.equal(nodes().filter((row) => row.kind === 'collapsed').length, 1);
    assert.equal(nodes().at(-1)?.role, 'user');
  } finally { e.cleanup(); }
});

test('sliding duplicate messages keeps independent keys for surviving occurrences', async () => {
  const e = await setup();
  try {
    e.receive(blockSync(1));
    e.answerEvaluate([user('dup'), user('dup'), user('dup')]);
    await e.tick();
    const before = e.store.visibleMessages.map((row) => row.key);
    assert.equal(new Set(before).size, 3);
    e.receive(blockSync(2));
    e.answerEvaluate([user('dup'), user('dup')]);
    await e.tick();
    assert.deepEqual(e.store.visibleMessages.map((row) => row.key), before.slice(1));
  } finally {
    e.cleanup();
  }
});

test('sliding the view preserves retained keys and hands off the streaming row', async () => {
  const e = await setup();
  try {
    const rows = Array.from({ length: 50 }, (_, i) => user(`message ${i}`));
    e.receive(blockSync(1));
    e.answerEvaluate(rows);
    await e.tick();
    const retained = e.store.visibleMessages.slice(1).map((row) => row.key);
    e.receive(chunk(1, 'reply', '', 'gen-slide'));
    const liveKey = e.store.visibleMessages.at(-1)!.key;
    e.receive(blockSync(2));
    e.answerEvaluate([...rows.slice(1), assistant('reply', 'gen-slide')]);
    await e.tick();
    assert.deepEqual(e.store.visibleMessages.map((row) => row.key), [...retained, liveKey]);
    const count = e.sent.length;
    e.receive(blockSync(2));
    e.receive(blockSync(1));
    assert.equal(e.sent.length, count);
  } finally {
    e.cleanup();
  }
});

test('compaction hides live summaries and publishes only the final folded entries', async () => {
  const e = await setup();
  try {
    const tag = { compact: true };
    const summary = { ...assistant('summary', 'gen-compact'), tag };
    const old = { ...assistant('previous', 'gen-old'), tag };
    e.receive(blockSync(1));
    e.answerEvaluate([old, user('question')]);
    await e.tick();
    e.receive({ type: 'agent.sync', agents: [{ ...agent, sync_payload: { phase: 'compact' } }] });
    const before = e.sent.length;
    e.receive(chunk(1, 'partial', '', 'gen-compact', tag));
    assert.equal(e.store.visibleMessages.length, 2);
    e.receive(full('gen-compact', 'summary', tag, summary));
    assert.equal(e.store.visibleMessages.length, 2);
    for (const revision of [2, 3, 4, 5]) e.receive(blockSync(revision));
    assert.equal(e.sent.length, before);
    assert.equal(e.store.visibleMessages.length, 2);
    e.receive({ type: 'agent.sync', agents: [{ ...agent, sync_payload: { phase: 'idle' } }] });
    e.answerEvaluate([old, user('question'), summary]);
    await e.tick();
    const groups = groupProcessEntries(e.store.visibleMessages);
    assert.deepEqual(groups.map((row) => row.tagGroup?.status ?? row.role), ['compacted', 'user', 'compacted']);
    assert.equal(groups[2]?.tagGroup?.entries[0]?.content, 'summary');
    assert.notEqual(groups[0]?.key, groups[2]?.key);
  } finally {
    e.cleanup();
  }
});

test('leaving the compact phase re-checks the Block view', async () => {
  const e = await setup();
  try {
    e.receive({ type: 'agent.sync', agents: [{ ...agent, sync_payload: { phase: 'compact' } }] });
    const before = e.sent.filter((x) => x.type === 'agent.evaluate').length;
    e.receive({ type: 'agent.sync', agents: [{ ...agent, sync_payload: { phase: 'idle' } }] });
    assert.equal(e.sent.filter((x) => x.type === 'agent.evaluate').length, before + 1);
  } finally {
    e.cleanup();
  }
});

test('context meter keeps the last reported usage through reasoning and text chunks', async () => {
  const e = await setup();
  try {
    const measured = (id: string, input: number, output: number) => ({
      ...assistant('answer', id),
      usage: { input_tokens: input, output_tokens: output, cache_hit_tokens: null },
    });
    assert.equal(e.store.contextTokens, null);
    e.receive(blockSync(1));
    e.answerEvaluate([measured('old', 100, 12), user('question')]);
    await e.tick();
    assert.equal(e.store.contextTokens, 112);
    e.receive(chunk(1, '', 'thinking', 'new'));
    assert.equal(e.store.contextTokens, 112);
    e.receive(chunk(2, 'text', 'thinking', 'new'));
    assert.equal(e.store.contextTokens, 112);
    e.receive(full('new', 'answer', null, measured('new', 150, 20)));
    assert.equal(e.store.contextTokens, 170);
    e.receive(blockSync(2));
    e.answerEvaluate([measured('new', 150, 20), assistant('no usage', 'other')]);
    await e.tick();
    assert.equal(e.store.contextTokens, 170);
    e.receive(blockSync(3));
    e.answerEvaluate([measured('zero', 0, 0)]);
    await e.tick();
    assert.equal(e.store.contextTokens, 0);
    e.receive(blockSync(4));
    e.answerEvaluate([]);
    await e.tick();
    assert.equal(e.store.contextTokens, null);
  } finally {
    e.cleanup();
  }
});

test('chunk snapshots overwrite by sequence and full corrects without persisting', async () => {
  const e = await setup();
  try {
    e.receive(full('gen-orphan', 'no chunk'));
    assert.equal(e.store.visibleMessages.length, 0);
    e.receive(chunk(1, 'late chunk', '', 'gen-orphan'));
    assert.equal(e.store.visibleMessages.length, 0);
    e.receive(chunk(1, 'a', '', 'gen-1'));
    e.receive(chunk(2, 'ab', 'think', 'gen-1'));
    e.receive(chunk(1, 'stale', '', 'gen-1'));
    assert.equal(e.store.visibleMessages.length, 1);
    assert.equal(e.store.visibleMessages[0]?.content, 'ab');
    assert.equal(e.store.visibleMessages[0]?.thinking, 'think');
    e.receive(full('gen-1', 'complete', null));
    assert.equal(e.store.visibleMessages.length, 1);
    assert.equal(e.store.visibleMessages[0]?.content, 'complete');
    e.receive(chunk(3, 'late', '', 'gen-1'));
    assert.equal(e.store.visibleMessages[0]?.content, 'complete');
    // Full does not add a persisted message; a later evaluate replaces the stream
    // only when a matching request_id is present.
    const refresh = e.store.refreshAgentView();
    const wire = e.sent.at(-1)!;
    e.receive(evaluateReply(wire.id, [user('question'), assistant('persisted', 'gen-1')]));
    await refresh;
    await e.tick();
    assert.equal(e.store.visibleMessages.filter((m) => m.role === 'assistant').length, 1);
    assert.equal(e.store.visibleMessages[1]?.content, 'persisted');
  } finally {
    e.cleanup();
  }
});

test('stream replacement matches request_id and not identical content', async () => {
  const e = await setup();
  try {
    e.receive(chunk(1, 'same text', '', 'gen-1'));
    e.receive(
      full('gen-1', 'same text', null, {
        type: 'assistant',
        request_id: 'gen-1',
        content: 'same text',
        tool_calls: [],
        stop_reason: 'completed',
      }),
    );
    const refresh = e.store.refreshAgentView();
    const wire = e.sent.at(-1)!;
    e.receive(
      evaluateReply(wire.id, [
        { type: 'assistant', request_id: 'different-generation', content: 'same text', tool_calls: [] },
      ]),
    );
    await refresh;
    await e.tick();
    assert.equal(e.store.visibleMessages.length, 2);
    assert.equal(e.store.visibleMessages[0]?.content, 'same text');
    assert.equal(e.store.visibleMessages[1]?.content, 'same text');
  } finally {
    e.cleanup();
  }
});

test('older pages request only missing positions and preserve duplicate suffix keys', async () => {
  const e = await setup();
  try {
    const first = e.store.refreshAgentView();
    const fifty = Array.from({ length: 50 }, (_, i) => user(`m${i}`));
    e.receive(evaluateReply(e.sent.at(-1)!.id, fifty));
    await first;
    const keys = e.store.visibleMessages.map((m) => m.key);
    e.store.loadOlderHistory();
    const next = e.sent.at(-1)!;
    assert.equal(next.message.expression, '(history + compact + recent)[len-100:len-50]');
    e.store.loadOlderHistory();
    assert.equal(e.sent.at(-1)!.id, next.id);
    e.receive(evaluateReply(next.id, fifty));
    await e.tick();
    assert.equal(e.store.visibleMessages.length, 100);
    assert.deepEqual(e.store.visibleMessages.slice(50).map((m) => m.key), keys);
    assert.equal(new Set(e.store.visibleMessages.map((m) => m.key)).size, 100);
    e.store.loadOlderHistory();
    const last = e.sent.at(-1)!;
    assert.equal(last.message.expression, '(history + compact + recent)[len-150:len-100]');
    e.receive(evaluateReply(last.id, [user('oldest')]));
    await e.tick();
    assert.equal(e.store.memoryHasOlder, false);
    assert.equal(e.store.visibleMessages.length, 101);
    assert.equal(e.store.visibleMessages[0]!.content, 'oldest');
  } finally {
    e.cleanup();
  }
});

test('twenty uninterrupted history pages transfer exactly one thousand positions', async () => {
  const e = await setup();
  try {
    for (let i = 0; i < 20; i++) {
      if (i) e.store.loadOlderHistory();
      else void e.store.refreshAgentView();
      const wire = e.sent.at(-1)!;
      const start = 1000 - 50 * (i + 1);
      const limit = 50 * (i + 1);
      const skip = 50 * i;
      const end = skip ? `len-${skip}` : 'len';
      assert.equal(wire.message.expression, `(history + compact + recent)[len-${limit}:${end}]`);
      e.receive(evaluateReply(wire.id, Array.from({ length: 50 }, (_, j) => user(`m${start + j}`))));
      await e.tick();
    }
    assert.deepEqual(e.store.visibleMessages.map((m) => m.content),
      Array.from({ length: 1000 }, (_, i) => `m${i}`));
    e.receive(blockSync(1));
    const refresh = e.sent.at(-1)!;
    assert.equal(refresh.message.expression, '(history + compact + recent)[len-1000:len]');
    e.receive(evaluateReply(refresh.id, [user('after restore')]));
    await e.tick();
    assert.equal(e.store.visibleMessages.length, 1);
  } finally {
    e.cleanup();
  }
});

test('older page failure can retry the same range and an empty page ends pagination', async () => {
  const e = await setup();
  try {
    const first = e.store.refreshAgentView();
    e.receive(evaluateReply(e.sent.at(-1)!.id, Array.from({ length: 50 }, () => user('same'))));
    await first;
    e.store.loadOlderHistory();
    const failed = e.sent.at(-1)!;
    e.receive({ type: 'agent.evaluate.result', id: failed.id, success: false,
      error: { code: 'StorageFailed', message: 'failed' } });
    await e.tick();
    assert.equal(e.store.memoryHasOlder, true);
    e.store.loadOlderHistory();
    const retry = e.sent.at(-1)!;
    assert.notEqual(retry.id, failed.id);
    assert.equal(retry.message.expression, failed.message.expression);
    e.receive(evaluateReply(retry.id, []));
    await e.tick();
    assert.equal(e.store.visibleMessages.length, 50);
    assert.equal(e.store.memoryHasOlder, false);
  } finally {
    e.cleanup();
  }
});

test('block changes during an older page invalidate the splice and refresh the snapshot', async () => {
  const e = await setup();
  try {
    const first = e.store.refreshAgentView();
    e.receive(evaluateReply(e.sent.at(-1)!.id, Array.from({ length: 50 }, () => user('existing'))));
    await first;
    e.store.loadOlderHistory();
    const stale = e.sent.at(-1)!;
    e.receive(blockSync(3));
    e.receive(blockSync(4));
    e.receive(evaluateReply(stale.id, [user('stale')]));
    await e.tick();
    const refresh = e.sent.at(-1)!;
    assert.equal(refresh.message.expression, '(history + compact + recent)[len-50:len]');
    assert.equal(e.store.visibleMessages.length, 50);
    e.receive(evaluateReply(refresh.id, [user('restored')]));
    await e.tick();
    assert.deepEqual(e.store.visibleMessages.map((m) => m.content), ['restored']);
  } finally {
    e.cleanup();
  }
});

test('reconnect rejects in-flight evaluate and requeries the view after state', async () => {
  const e = await setup();
  try {
    const pending = e.store.refreshAgentView();
    const wire = e.sent.at(-1)!;
    assert.equal(wire.type, 'agent.evaluate');
    const mark = e.sent.length;
    e.sockets[0]!.onclose?.();
    await pending;
    assert.equal(e.store.visibleMessages.length, 0);
    e.store.connect();
    e.sockets.at(-1)!.onopen?.();
    e.receive({
      type: 'connection.register.result',
      id: e.sent.at(mark)!.id,
      success: true,
      client: { name: 'webui-test', client_type: 'webui' },
    });
    e.receive({
      type: 'workspace.res',
      id: e.sent.slice(mark).find((x) => x.type === 'workspace.req')!.id,
      success: true,
      workspaces: [ws],
    });
    e.receive({
      type: 'agent.res',
      id: e.sent.slice(mark).find((x) => x.type === 'agent.req')!.id,
      success: true,
      agents: [agent],
    });
    const after = e.sent.slice(mark);
    assert.ok(after.some((x) => x.type === 'agent.usage.req'));
    assert.ok(after.some((x) => x.type === 'agent.evaluate'));
    assert.ok(after.some((x) => x.type === 'agent.turn.req'));
  } finally {
    e.cleanup();
  }
});

/* ------------------------------------------------------------------ */
/* Commands and operations                                            */
/* ------------------------------------------------------------------ */

test('sendMessage sends one named user frame without wake or MCL wrappers', async () => {
  const e = await setup();
  try {
    await assert.rejects(e.store.sendMessage('', [{ media_type: 'text/html', data: 'YWJj' }]), /Invalid attachment/);
    const pending = e.store.sendMessage('hello', [
      { media_type: 'image/png', data: 'YWJj' },
      { media_type: 'audio/mpeg', data: 'SUQz', name: 'local.mp3', size: 3 },
    ]);
    const wire = e.sent.at(-1)!;
    assert.equal(wire.type, 'agent.message.send');
    assert.deepEqual(wire.message, {
      address,
      messages: [
        {
          type: 'user',
          content: 'hello',
          data: [
            { media_type: 'image/png', data: 'YWJj' },
            { media_type: 'audio/mpeg', data: 'SUQz' },
          ],
        },
      ],
    });
    assert.equal('created_at_ms' in wire.message.messages[0], false);
    assert.equal('tag' in wire.message.messages[0], false);
    e.receive({ type: 'agent.message.send.result', ...operationResult(wire.id) });
    assert.equal(await pending, true);
    assert.ok(!e.sent.some((x) => x.type === 'agent.wake' || x.type === 'mcl.execute'));
    assert.equal(e.sent.filter((x) => x.type === 'agent.message.send').length, 1);
  } finally {
    e.cleanup();
  }
});

test('sendMessage failure surfaces protocol code and does not auto retry', async () => {
  const e = await setup();
  try {
    const pending = e.store.sendMessage('keep');
    const wire = e.sent.at(-1)!;
    e.receive({
      type: 'agent.message.send.result',
      id: wire.id,
      success: false,
      error: { code: 'Rejected', message: 'send rejected', details: { reason: 'x' } },
    });
    await assert.rejects(pending, (error: Error & { code?: string; details?: unknown }) => {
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

test('compactContext sends agent.driver.send directly without config or tool calls', async () => {
  const e = await setup();
  try {
    const mark = e.sent.length;
    const pending = e.store.compactContext();
    const wire = e.sent.at(-1)!;
    assert.equal(wire.type, 'agent.driver.send');
    assert.deepEqual(wire.message, { address, value: { type: 'compact' } });
    assert.equal(e.sent.length, mark + 1);
    e.receive({ type: 'agent.driver.send.result', ...operationResult(wire.id) });
    assert.equal(await pending, true);
    assert.ok(!e.sent.slice(mark).some((x) => x.type === 'agent.tool.call' || x.type === 'agent.config.get'));
  } finally {
    e.cleanup();
  }
});

test('compactContext surfaces delivery failure without retrying', async () => {
  const e = await setup();
  try {
    const pending = e.store.compactContext();
    const wire = e.sent.at(-1)!;
    e.receive({
      type: 'agent.driver.send.result',
      id: wire.id,
      success: false,
      error: { code: 'Rejected', message: 'queue full' },
    });
    await assert.rejects(pending, /queue full/);
    assert.equal(e.sent.filter((x) => x.type === 'agent.driver.send').length, 1);
  } finally {
    e.cleanup();
  }
});

test('continue availability follows only the latest persisted window message', async () => {
  const e = await setup();
  try {
    assert.equal(e.store.selectedMemoryView?.loaded, true);
    assert.equal(e.store.selectedMemoryView?.messages.length, 0);
    assert.equal(e.store.selectedCanContinue, false);

    const refresh = e.store.refreshAgentView();
    const wire = e.sent.at(-1)!;
    assert.equal(wire.type, 'agent.evaluate');
    assert.equal(wire.message.expression, '(history + compact + recent)[len-50:len]');
    e.receive(evaluateReply(wire.id, [user('hello')]));
    await refresh;
    await e.tick();
    assert.equal(e.store.selectedCanContinue, true);

    // Only an assistant with the exact completed stop reason blocks continuing.
    await loadMemoryMessages(e, [user('hello'), assistant('done', 'req-1')]);
    assert.equal(e.store.selectedCanContinue, false);

    for (const stopReason of ['length', 'content_filter', 'tool_calls'] as const) {
      await loadMemoryMessages(e, [user('hello'), partialAssistant(stopReason)]);
      assert.equal(e.store.selectedCanContinue, true, `stop_reason=${stopReason}`);
    }
    await loadMemoryMessages(e, [user('hello'), partialAssistant()]);
    assert.equal(e.store.selectedCanContinue, true);
    await loadMemoryMessages(e, [
      user('hello'),
      { type: 'tool_call', tool_call_id: 'call-1', tool_name: 'read_file', content: 'x', failed: false },
    ]);
    assert.equal(e.store.selectedCanContinue, true);

    // A temporary stream or notification never overrides the persisted tail.
    await loadMemoryMessages(e, [user('hello'), assistant('done', 'req-2')]);
    assert.equal(e.store.selectedCanContinue, false);
    e.receive(chunk(1, 'partial text', '', 'gen-tail'));
    e.receive({
      type: 'agent.driver.notify',
      address,
      value: { type: 'error', message: 'not a continuation signal' },
    });
    e.receive({ type: 'agent.sync', agents: [{ ...agent, sync_payload: { phase: 'failed' } }] });
    assert.equal(e.store.selectedCanContinue, false);
  } finally {
    e.cleanup();
  }
});

test('continue is blocked while loading, failed to refresh, busy, compacting, or disconnected', async () => {
  const e = await setup();
  try {
    await loadMemoryMessages(e, [user('hello')]);
    assert.equal(e.store.selectedCanContinue, true);

    // A refresh in flight is not trustworthy yet.
    const refresh = e.store.refreshAgentView();
    const wire = e.sent.at(-1)!;
    assert.equal(e.store.selectedCanContinue, false);
    e.receive({
      type: 'agent.evaluate.result',
      id: wire.id,
      success: false,
      error: { code: 'Rejected', message: 'context refresh failed' },
    });
    await refresh;
    await e.tick();
    assert.match(e.store.selectedMemoryError, /context refresh failed/);
    // The old messages remain, but a failed refresh still forbids continuing.
    assert.equal(e.store.selectedMemoryView?.messages.length, 1);
    assert.equal(e.store.selectedCanContinue, false);

    await loadMemoryMessages(e, [user('hello')]);
    assert.equal(e.store.selectedCanContinue, true);

    e.receive({ type: 'agent.turn.sync', address, turn: 'turn-1' });
    assert.equal(e.store.selectedAgentIdle, false);
    assert.equal(e.store.selectedCanContinue, false);
    e.receive({ type: 'agent.turn.sync', address, turn: null });
    assert.equal(e.store.selectedCanContinue, true);

    for (const phase of ['inference', 'toolcall', 'retry', 'compact'] as const) {
      e.receive({ type: 'agent.sync', agents: [{ ...agent, sync_payload: { phase } }] });
      assert.equal(e.store.selectedCanContinue, false, `phase=${phase}`);
    }
    e.receive({ type: 'agent.sync', agents: [{ ...agent, sync_payload: { phase: 'idle' } }] });
    // Leaving compact triggers a fresh window read; continue stays blocked until it lands.
    assert.equal(e.store.selectedCanContinue, false);
    const reload = e.sent.at(-1)!;
    assert.equal(reload.type, 'agent.evaluate');
    e.receive(evaluateReply(reload.id, [user('hello')]));
    await e.tick();
    await e.tick();
    assert.equal(e.store.selectedCanContinue, true);

    e.store.disconnect();
    assert.equal(e.store.selectedCanContinue, false);
  } finally {
    e.cleanup();
  }
});

test('continue sends only agent.driver.send continue and prevents duplicate sends', async () => {
  const e = await setup();
  try {
    await assert.rejects(e.store.continueAgent(), /not available/);
    assert.equal(e.sent.filter((wire) => wire.type === 'agent.driver.send').length, 0);

    await loadMemoryMessages(e, [user('hello'), partialAssistant('length')]);
    assert.equal(e.store.selectedCanContinue, true);
    const mark = e.sent.length;
    const pending = e.store.continueAgent();
    const wire = e.sent.at(-1)!;
    assert.equal(wire.type, 'agent.driver.send');
    assert.deepEqual(wire.message, { address, value: { type: 'continue' } });
    assert.equal(e.sent.length, mark + 1);
    assert.ok(!e.sent.slice(mark).some((item) => item.type === 'agent.message.send'));
    assert.equal(e.store.selectedMemoryView?.messages.length, 2);

    // A second click while the first request is in flight does not send again.
    await assert.rejects(e.store.continueAgent(), /already in flight/);
    assert.equal(e.sent.filter((item) => item.type === 'agent.driver.send').length, 1);

    e.receive({ type: 'agent.driver.send.result', ...operationResult(wire.id) });
    assert.equal(await pending, true);
    assert.equal(e.store.selectedMemoryView?.messages.length, 2);
    assert.equal(e.sent.filter((item) => item.type === 'agent.message.send').length, 0);

    // A delivered completed assistant blocks any further continue request.
    await loadMemoryMessages(e, [user('hello'), assistant('done', 'req-3')]);
    assert.equal(e.store.selectedCanContinue, false);
    const before = e.sent.length;
    await assert.rejects(e.store.continueAgent(), /not available/);
    assert.equal(e.sent.length, before);

    // Delivery failure is surfaced without retrying.
    await loadMemoryMessages(e, [user('again'), partialAssistant()]);
    const failed = e.store.continueAgent();
    const failedWire = e.sent.at(-1)!;
    e.receive({
      type: 'agent.driver.send.result',
      id: failedWire.id,
      success: false,
      error: { code: 'Rejected', message: 'cannot continue now' },
    });
    await assert.rejects(failed, /cannot continue now/);
    assert.equal(e.sent.filter((item) => item.type === 'agent.driver.send').length, 2);
  } finally {
    e.cleanup();
  }
});

test('empty or thinking-only temporary full is discarded without affecting continue', async () => {
  const e = await setup();
  try {
    await loadMemoryMessages(e, [user('hello')]);
    assert.equal(e.store.selectedCanContinue, true);

    // Thinking-only chunk followed by an empty full: backend skips persistence,
    // and the temporary row must not remain visible.
    e.receive(chunk(1, '', 'thinking only', 'gen-empty'));
    assert.equal(e.store.visibleMessages.length, 2);
    e.receive({
      type: 'agent.message.full.sync',
      address,
      turn: 'turn-1',
      generation: 'gen-empty',
      tag: null,
      message: {
        type: 'assistant',
        request_id: 'gen-empty',
        content: '',
        reasoning: 'thinking only',
        tool_calls: [],
        stop_reason: 'completed',
      },
    });
    assert.equal(e.store.visibleMessages.length, 1);
    assert.equal(e.store.selectedCanContinue, true);
    e.receive(chunk(2, 'late text', '', 'gen-empty'));
    assert.equal(e.store.visibleMessages.length, 1);
    assert.equal(e.store.selectedCanContinue, true);

    // A full with tool calls but no text is real content and stays visible.
    e.receive(chunk(1, '', 'planning tools', 'gen-tool'));
    e.receive({
      type: 'agent.message.full.sync',
      address,
      turn: 'turn-1',
      generation: 'gen-tool',
      tag: null,
      message: {
        type: 'assistant',
        request_id: 'gen-tool',
        content: '',
        reasoning: '',
        tool_calls: [{ id: 'call-1', tool_name: 'read_file', arguments: '{}' }],
        stop_reason: 'tool_calls',
      },
    });
    const toolRow = e.store.visibleMessages.find((message) => message.id === 'gen-tool');
    assert.ok(toolRow);
    assert.equal(toolRow?.toolCalls.length, 1);

    // A thinking-only stream that settles without a persisted full is removed
    // when the Driver leaves the active phase, without changing continue.
    e.receive(chunk(1, '', 'aborted thinking', 'gen-aborted'));
    assert.equal(e.store.visibleMessages.some((message) => message.id === 'gen-aborted'), true);
    e.receive({ type: 'agent.sync', agents: [{ ...agent, sync_payload: { phase: 'idle' } }] });
    assert.equal(e.store.visibleMessages.some((message) => message.id === 'gen-aborted'), false);
    assert.equal(e.store.selectedCanContinue, true);
  } finally {
    e.cleanup();
  }
});

test('tool calls return result messages, including business failures and empty call lists', async () => {
  const e = await setup();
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

test('evaluate, config and whole-agent block operations use named direct data', async () => {
  const e = await setup();
  try {
    const evalPending = e.store.evaluateAgent('recent[len-10:len]');
    const evalWire = e.sent.at(-1)!;
    assert.equal(evalWire.type, 'agent.evaluate');
    assert.deepEqual(evalWire.message, { address, expression: 'recent[len-10:len]' });
    e.receive(evaluateReply(evalWire.id, [user('x')]));
    assert.equal((await evalPending).length, 1);

    const get = e.store.getAgentConfig();
    const getWire = e.sent.at(-1)!;
    assert.equal(getWire.type, 'agent.config.get');
    e.receive({ type: 'agent.config.get.result', ...operationResult(getWire.id, { inference: { model: 'r' } }) });
    assert.deepEqual(await get, { inference: { model: 'r' } });

    const set = e.store.setAgentConfig('inference.model', 'r');
    const setWire = e.sent.at(-1)!;
    assert.equal(setWire.type, 'agent.config.set');
    assert.deepEqual(setWire.message, { address, path: 'inference.model', value: 'r' });
    e.receive({ type: 'agent.config.set.result', ...operationResult(setWire.id) });
    assert.equal(await set, true);

    const del = e.store.deleteAgentConfig('inference.model');
    const delWire = e.sent.at(-1)!;
    assert.equal(delWire.type, 'agent.config.delete');
    e.receive({ type: 'agent.config.delete.result', ...operationResult(delWire.id) });
    assert.equal(await del, true);

    const create = e.store.createAgentBlock('notes');
    const createWire = e.sent.at(-1)!;
    assert.equal(createWire.type, 'agent.block.create');
    assert.deepEqual(createWire.message, { address, block: 'notes' });
    e.receive({ type: 'agent.block.create.result', ...operationResult(createWire.id) });
    assert.equal(await create, true);

    const append = e.store.appendAgentBlock('recent', [user('a')]);
    const appendWire = e.sent.at(-1)!;
    assert.equal(appendWire.type, 'agent.block.append');
    assert.deepEqual(appendWire.message, { address, block: 'recent', messages: [user('a')] });
    e.receive({ type: 'agent.block.append.result', ...operationResult(appendWire.id) });
    assert.equal(await append, true);

    const snapshot = e.store.snapshotAgentBlock('before_compact');
    const snapWire = e.sent.at(-1)!;
    assert.equal(snapWire.type, 'agent.block.snapshot');
    assert.deepEqual(snapWire.message, { address, name: 'before_compact' });
    e.receive({ type: 'agent.block.snapshot.result', ...operationResult(snapWire.id) });
    assert.equal(await snapshot, true);
    await assert.rejects(e.store.snapshotAgentBlock('.bad'), /Snapshot name/);

    const list = e.store.listAgentBlockSnapshots();
    const listWire = e.sent.at(-1)!;
    assert.equal(listWire.type, 'agent.block.snapshots');
    assert.deepEqual(listWire.message, { address });
    e.receive({
      type: 'agent.block.snapshots.result',
      ...operationResult(listWire.id, {
        timeline: { snapshot_id: 0, name: '@', file_name: '@.sqlite', upstream_id: 1 },
        snapshots: [{ snapshot_id: 1, name: 's', file_name: 's.sqlite', upstream_id: null }],
      }),
    });
    const listing = await list;
    assert.equal(listing.snapshots.length, 1);

    const restore = e.store.restoreAgentBlock(1n);
    const restoreWire = e.sent.at(-1)!;
    assert.equal(restoreWire.type, 'agent.block.restore');
    assert.deepEqual(restoreWire.message, { address, id: 1 });
    e.receive({ type: 'agent.block.restore.result', ...operationResult(restoreWire.id) });
    assert.equal(await restore, true);
    await assert.rejects(e.store.restoreAgentBlock(0n), /positive u64/);
  } finally {
    e.cleanup();
  }
});

test('turn start/finish, driver send and tool import use named operations', async () => {
  const e = await setup();
  try {
    const start = e.store.startAgentTurn();
    const startWire = e.sent.at(-1)!;
    assert.equal(startWire.type, 'agent.turn.start');
    e.receive({ type: 'agent.turn.start.result', ...operationResult(startWire.id, 'turn-new') });
    assert.equal(await start, 'turn-new');

    const finish = e.store.finishAgentTurn('turn-new');
    const finishWire = e.sent.at(-1)!;
    assert.equal(finishWire.type, 'agent.turn.finish');
    e.receive({ type: 'agent.turn.finish.result', ...operationResult(finishWire.id) });
    assert.equal(await finish, true);

    const send = e.store.sendAgentDriver({ type: 'custom', value: 1 });
    const sendWire = e.sent.at(-1)!;
    assert.equal(sendWire.type, 'agent.driver.send');
    assert.deepEqual(sendWire.message, { address, value: { type: 'custom', value: 1 } });
    e.receive({ type: 'agent.driver.send.result', ...operationResult(sendWire.id) });
    assert.equal(await send, true);
    await assert.rejects(e.store.sendAgentDriver(undefined), /required/);

    const imported = e.store.importAgentTool('lookup', 'tool:margatroid/lookup:dev');
    const importWire = e.sent.at(-1)!;
    assert.equal(importWire.type, 'agent.tool.import');
    e.receive({ type: 'agent.tool.import.result', ...operationResult(importWire.id) });
    assert.equal(await imported, true);
    await assert.rejects(e.store.importAgentTool('lookup', 'margatroid/lookup'), /tool:scope\/name:tag/);
  } finally {
    e.cleanup();
  }
});

test('abortTurn uses the current turn and ignores unrelated or stale receipts', async () => {
  const e = await setup();
  try {
    e.receive({ type: 'agent.turn.sync', address, turn: 'turn-9' });
    assert.equal(e.store.canAbortTurn, true);
    const pending = e.store.abortTurn();
    const wire = e.sent.at(-1)!;
    assert.equal(wire.type, 'agent.turn.abort');
    assert.deepEqual(wire.message, { address, turn: 'turn-9' });
    e.receive({ type: 'agent.turn.sync', address, turn: 'turn-10' });
    e.receive({ type: 'agent.turn.abort.result', id: wire.id, success: true });
    await pending;
    assert.equal(e.store.canAbortTurn, true);
    e.receive({ type: 'agent.turn.abort.result', id: 'unrelated', success: true });
    assert.equal(e.store.canAbortTurn, true);
  } finally {
    e.cleanup();
  }
});

test('single-message edits use the read revision and never send neighbouring messages', async () => {
  const e = await setup();
  try {
    const block = 'recent';
    const revision = 'c'.repeat(64);
    const rows = [user('1'), user('2'), user('3')];
    const read = e.store.readAgentBlock(block);
    const query = e.sent.at(-1)!;
    assert.equal(query.type, 'agent.block.read');
    assert.deepEqual(query.message, { address, block });
    e.receive({ type: 'agent.block.read.result', ...operationResult(query.id, { messages: rows, revision }) });
    assert.deepEqual(await read, { messages: rows, revision });
    const mark = e.sent.length;
    await assert.rejects(
      e.store.editAgentBlockMessage(block, 1, revision, { type: 'user', content: 'x', sequence: 2 }),
      /sequence|standard/,
    );
    await assert.rejects(e.store.editAgentBlockMessage(block, -1, revision, null), /index/);
    await assert.rejects(e.store.editAgentBlockMessage(block, 1, '', null), /revision/);
    assert.equal(e.sent.length, mark);
    const replacement = { type: 'user' as const, content: 'changed' };
    for (const item of [replacement, null]) {
      const write = e.store.editAgentBlockMessage(block, 1, revision, item);
      const command = e.sent.at(-1)!;
      assert.equal(command.type, 'agent.block.edit');
      assert.deepEqual(command.message, { address, block, index: 1, revision, messages: item ? [item] : [] });
      if (item) {
        e.receive({ type: 'agent.block.edit.result', ...operationResult(command.id) });
        assert.equal(await write, true);
      } else {
        e.receive({
          type: 'agent.block.edit.result',
          id: command.id,
          success: false,
          error: { code: 'BlockConflict', message: 'context changed' },
        });
        await assert.rejects(write, { code: 'BlockConflict' });
      }
    }
    assert.equal(e.sent.length, mark + 2);
  } finally {
    e.cleanup();
  }
});

test('editing messages preserves existing created_at_ms and never invents one', async () => {
  const e = await setup();
  try {
    const block = 'recent';
    const revision = 'd'.repeat(64);
    const timed = { ...user('old'), created_at_ms: 1780000000600 };
    const read = e.store.readAgentBlock(block);
    const query = e.sent.at(-1)!;
    e.receive({
      type: 'agent.block.read.result',
      ...operationResult(query.id, { messages: [timed], revision }),
    });
    assert.deepEqual(await read, { messages: [timed], revision });

    const replacement = { type: 'user', content: 'edited', created_at_ms: timed.created_at_ms };
    const write = e.store.editAgentBlockMessage(block, 0, revision, replacement);
    const command = e.sent.at(-1)!;
    assert.equal(command.type, 'agent.block.edit');
    assert.deepEqual(command.message, {
      address,
      block,
      index: 0,
      revision,
      messages: [replacement],
    });
    e.receive({ type: 'agent.block.edit.result', ...operationResult(command.id) });
    assert.equal(await write, true);

    // An untimed message stays untimed: the frontend adds neither field.
    const untimed = { type: 'user', content: 'no time' };
    const writeUntimed = e.store.editAgentBlockMessage(block, 0, revision, untimed);
    const untimedCommand = e.sent.at(-1)!;
    assert.deepEqual(untimedCommand.message.messages, [untimed]);
    assert.equal('created_at_ms' in untimedCommand.message.messages[0], false);
    assert.equal('tag' in untimedCommand.message.messages[0], false);
    e.receive({ type: 'agent.block.edit.result', ...operationResult(untimedCommand.id) });
    await writeUntimed;
  } finally {
    e.cleanup();
  }
});

test('wrapper and config document operations send only the requested command', async () => {
  const e = await setup();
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
      e.receive({ type: 'agent.sync', agents: [{ ...agent, wrapper: alias }] });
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
    await assert.rejects(e.store.updateAgentConfig('x'.repeat(1048577), revision), /1 MiB/);
  } finally {
    e.cleanup();
  }
});

test('imported Agent start uses the ordinary existing mode', async () => {
  const e = await setup();
  try {
    const pending = e.store.startAgentExisting(workspace, 'assistant-2');
    const wire = e.sent.at(-1)!;
    assert.equal(wire.type, 'agent.start');
    assert.deepEqual(wire.message, {
      mode: 'existing',
      workspace,
      node_name: 'assistant-2',
    });
    const mark = e.sent.length;
    e.receive({ type: 'agent.start.result', id: wire.id, success: true });
    await pending;
    assert.deepEqual(e.sent.slice(mark).map((request) => request.type), ['workspace.req', 'agent.req']);
  } finally {
    e.cleanup();
  }
});

test('an Agent database upgrade names the versions, refreshes workspace and keeps failures', async () => {
  const e = await setup();
  try {
    const upgrading = e.store.upgradeAgentDatabase(workspace, 'stopped-1', 11, 12);
    const wire = e.sent.at(-1)!;
    assert.equal(wire.type, 'agent.database.upgrade');
    assert.deepEqual(wire.message, {
      workspace,
      agent_id: 'stopped-1',
      from_version: 11,
      to_version: 12,
    });
    // A second operation waits for the running one instead of racing it.
    await assert.rejects(
      e.store.upgradeAgentDatabase(workspace, 'stopped-1', 11, 12),
      /Wait for the current workspace operation/,
    );
    const mark = e.sent.length;
    e.receive({ type: 'agent.database.upgrade.result', id: wire.id, success: true });
    await upgrading;
    assert.deepEqual(
      e.sent.slice(mark).map((request) => request.type),
      ['workspace.req'],
    );

    const failing = e.store.upgradeAgentDatabase(workspace, 'stopped-1', 11, 12);
    const failed = e.sent.at(-1)!;
    const before = e.sent.length;
    e.receive({
      type: 'agent.database.upgrade.result',
      id: failed.id,
      success: false,
      error: { code: 'DatabaseUpgrade', message: 'disk full' },
    });
    await assert.rejects(failing, { code: 'DatabaseUpgrade' });
    assert.deepEqual(e.sent.slice(before), []);
  } finally {
    e.cleanup();
  }
});

test('workspace registrations require a readable database report', () => {
  const parse = (database: unknown) =>
    parseServerMessage(
      JSON.stringify({
        type: 'workspace.sync',
        workspaces: [{ ...ws, agents: [{ ...ws.agents[0], database }] }],
      }),
    );
  for (const database of [
    { version: 12, current_version: 12, status: 'compatible' },
    { version: 11, current_version: 12, status: 'upgrade_required' },
    { version: 14, current_version: 12, status: 'newer' },
    { version: 9, current_version: 12, status: 'unsupported' },
    { version: null, current_version: 12, status: 'unavailable' },
  ])
    assert.ok(parse(database), JSON.stringify(database));
  for (const database of [
    null,
    undefined,
    {},
    { version: 12, current_version: 12 },
    { version: 12, current_version: 12, status: 'ready' },
    { version: '12', current_version: 12, status: 'compatible' },
    { version: 12.5, current_version: 12, status: 'compatible' },
    { version: -1, current_version: 12, status: 'compatible' },
    { version: 12, current_version: 12, status: 'compatible', extra: true },
  ])
    assert.equal(parse(database), null, JSON.stringify(database));
});

test('wrapper requires alias and config document requires a bare lowercase hex revision', async () => {  const e = await setup();
  try {
    const mark = e.sent.length;
    await assert.rejects(e.store.setAgentWrapper(undefined as never), /alias/);
    await assert.rejects(e.store.setAgentWrapper('  '), /alias/);
    const hex = 'a'.repeat(64);
    const parse = (data: unknown) =>
      parseServerMessage(
        JSON.stringify({ type: 'agent.config.read.result', ...operationResult('read', data) }),
      );
    for (const revision of [hex.slice(1), hex + '0', hex.toUpperCase(), 'g'.repeat(64), `sha256:${hex}`]) {
      assert.equal(parse({ content: '', revision }), null);
      await assert.rejects(e.store.updateAgentConfig('', revision), /revision/);
    }
    assert.equal(parse({ content: null, revision: hex }), null);
    assert.equal(parse({ content: '', revision: hex, extra: true }), null);
    for (const type of ['agent.wrapper.set.result', 'agent.config.update.result'])
      assert.equal(
        parseServerMessage(JSON.stringify({ type, ...operationResult('op', false) })),
        null,
      );
    assert.equal(e.sent.length, mark);
  } finally {
    e.cleanup();
  }
});

test('captured agent rejects route round trips, instance replacement and closing', async () => {
  const e = await setup();
  try {
    const route = e.store.captureAgentTarget();
    e.store.selectAgent(null);
    e.store.selectAgent(address);
    assert.throws(route);
    e.store.selectAgent(address);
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

test('selectModel persists, reads full inference and activates in order', async () => {
  const e = await setup();
  try {
    const pending = e.store.selectModel('default/model');
    const set = e.sent.at(-1)!;
    assert.equal(set.type, 'agent.config.set');
    assert.deepEqual(set.message, { address, path: 'inference.model', value: 'default/model' });
    e.receive({ type: 'agent.config.set.result', ...operationResult(set.id) });
    await e.tick();
    const get = e.sent.at(-1)!;
    assert.equal(get.type, 'agent.config.get');
    e.receive({
      type: 'agent.config.get.result',
      ...operationResult(get.id, { inference: { model: 'default/model', temperature: 0.2 } }),
    });
    await e.tick();
    const model = e.sent.at(-1)!;
    assert.equal(model.type, 'agent.model.set');
    assert.deepEqual(model.message, {
      address,
      parameters: { model: 'default/model', temperature: 0.2 },
    });
    e.receive({ type: 'agent.model.set.result', ...operationResult(model.id) });
    await pending;
  } finally {
    e.cleanup();
  }
});

test('selectModel reports partial success when activation fails after persistence', async () => {
  const e = await setup();
  try {
    const pending = e.store.selectModel('default/model');
    const set = e.sent.at(-1)!;
    e.receive({ type: 'agent.config.set.result', ...operationResult(set.id) });
    await e.tick();
    const get = e.sent.at(-1)!;
    e.receive({
      type: 'agent.config.get.result',
      ...operationResult(get.id, { inference: { model: 'default/model' } }),
    });
    await e.tick();
    const model = e.sent.at(-1)!;
    e.receive({
      type: 'agent.model.set.result',
      id: model.id,
      success: false,
      error: { code: 'InvalidRequest', message: 'unknown route' },
    });
    await assert.rejects(pending, /saved but activation failed: unknown route/);
  } finally {
    e.cleanup();
  }
});

test('selectModel stops when inference read does not retain the selected route id', async () => {
  const e = await setup();
  try {
    const pending = e.store.selectModel('default/model');
    const set = e.sent.at(-1)!;
    e.receive({ type: 'agent.config.set.result', ...operationResult(set.id) });
    await e.tick();
    const get = e.sent.at(-1)!;
    e.receive({ type: 'agent.config.get.result', ...operationResult(get.id, { inference: { model: 'other' } }) });
    await assert.rejects(pending, /activation failed/);
    assert.ok(!e.sent.some((x) => x.type === 'agent.model.set'));
  } finally {
    e.cleanup();
  }
});

test('log page cursors stay with their Agent when the selection changes', async () => {
  const second = { ...agent, address: '/demo/second', creator: { address: workspace, task_id: 'second' } };
  const e = await setup([ws], [agent, second]);
  try {
    e.store.selectAgent(address, workspace);
    e.store.loadLogHistory();
    const first = e.sent.at(-1)!;
    assert.equal(first.type, 'agent.log.req');
    e.store.selectAgent(second.address, workspace);
    e.receive({
      type: 'agent.log.res',
      id: first.id,
      address,
      success: true,
      records: [],
      next_before_sequence: 42,
      next_after_sequence: null,
    });
    e.store.loadLogHistory();
    const next = e.sent.at(-1)!;
    assert.deepEqual(next.message, { address: second.address, limit: 50 });
    e.receive({
      type: 'agent.log.res',
      id: next.id,
      address: second.address,
      success: true,
      records: [],
      next_before_sequence: null,
      next_after_sequence: null,
    });
    assert.equal(e.store.agentLogHistoryLoaded, true);
    e.store.selectAgent(address, workspace);
    assert.equal(e.store.agentLogHistoryLoaded, false);
    e.store.loadLogHistory();
    assert.equal(e.sent.at(-1)!.message.before_sequence, 42);
  } finally {
    e.cleanup();
  }
});

test('activity logs still load pages and sync while removed MCL audit messages are rejected', async () => {
  const e = await setup();
  try {
    e.store.selectAgent(address, workspace);
    e.store.loadLogHistory();
    const page = e.sent.at(-1)!;
    assert.equal(page.type, 'agent.log.req');
    e.receive({
      type: 'agent.log.res',
      id: page.id,
      address,
      success: true,
      records: [logRecord(1, 'first activity')],
      next_before_sequence: 1,
      next_after_sequence: null,
    });
    assert.deepEqual(
      e.store.selectedSessionLogs.map((entry) => [entry.timestamp, entry.message]),
      [[1780000000001, 'first activity']],
    );
    assert.equal(e.store.agentLogHistoryLoaded, false);

    e.receive({
      type: 'agent.log.sync',
      address,
      records: [logRecord(2, 'second activity')],
    });
    assert.deepEqual(
      e.store.selectedSessionLogs.map((entry) => entry.message),
      ['first activity', 'second activity'],
    );

    e.store.loadLogHistory();
    const failed = e.sent.at(-1)!;
    e.receive({
      type: 'agent.log.res',
      id: failed.id,
      address,
      success: false,
      error: { code: 'Unavailable', message: 'log store offline' },
    });
    assert.equal(e.store.logs.at(-1)?.level, 'ERROR');
    assert.equal(e.store.logs.at(-1)?.message, 'log store offline');
    assert.deepEqual(
      e.store.selectedSessionLogs.map((entry) => entry.message),
      ['first activity', 'second activity'],
    );
    assert.ok(!e.sent.some((wire) => String(wire.type).includes('agent.mcl')));
  } finally {
    e.cleanup();
  }
});

function mountInfoPanel() {
  class Host {
    parent: Host | null = null;
    children: Host[] = [];
    props: Record<string, unknown> = {};
    text = '';
    scrollTop = 0;
    scrollHeight = 0;
    constructor(public type: unknown) {
      markRaw(this);
    }
  }
  const descendants = (node: Host): Host[] =>
    node.children.flatMap((child) => [child, ...descendants(child)]);
  const text = (node: Host): string => node.text + node.children.map(text).join(' ');
  const renderer = createRenderer<Host, Host>({
    createElement: (type) => new Host(type),
    createText: (value) => Object.assign(new Host('text'), { text: value }),
    createComment: (value) => Object.assign(new Host('comment'), { text: value }),
    setText: (node, value) => {
      node.text = value;
    },
    setElementText: (node, value) => {
      node.text = value;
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
  const root = new Host('root');
  const app = renderer.createApp({ render: () => h(InfoPanel) });
  app.mount(root);
  return {
    root,
    descendants,
    text,
    async settle() {
      await nextTick();
      await nextTick();
    },
    unmount() {
      app.unmount();
    },
  };
}

test('driver error notices keep original text and only host request ids', () => {
  const quota = driverErrorNotice({
    type: 'error',
    code: 'ProviderError',
    message: 'provider reported stream failure (error): insufficient_balance_error',
    request_id: 'host-1',
    details: {
      provider_code: 'insufficient_balance_error',
      http_status: 402,
      retryable: false,
      request_id: 'provider-1',
    },
  });
  assert.deepEqual(quota, {
    message: 'provider reported stream failure (error): insufficient_balance_error',
    code: 'ProviderError',
    request_id: 'host-1',
  });
  assert.equal(driverErrorNotice({ type: 'error' })?.message, 'The Driver reported an error without a message.');
  assert.equal(driverErrorNotice({ type: 'info', message: 'not an error' }), null);
  assert.equal(driverErrorNotice(null), null);
  const notifications = driverErrorNotifications([
    {
      id: 'n1',
      timestamp: 1,
      value: { type: 'error', code: 'ResponseStatus', message: 'HTTP 402', details: { http_status: 402 } },
    },
    { id: 'n2', timestamp: 2, value: { type: 'info', message: 'ignored' } },
  ]);
  assert.deepEqual(notifications, [
    { id: 'n1', timestamp: 1, message: 'HTTP 402', code: 'ResponseStatus', request_id: null },
  ]);
});

test('workbench InfoPanel shows final Driver and context errors in the existing quiet styles', async () => {
  const e = await setup();
  try {
    e.receive({
      type: 'agent.sync',
      agents: [{ ...agent, sync_payload: { phase: 'inference' } }],
    });
    const value = {
      type: 'error',
      code: 'ResponseStatus',
      message: 'HTTP 402 Payment Required; message=Insufficient Balance',
      request_id: 'up-1',
      details: {
        http_status: 402,
        provider_code: 'insufficient_balance_error',
        provider_type: 'upstream_error',
        retryable: false,
      },
    };
    const before = e.sent.length;
    e.receive({ type: 'agent.driver.notify', address, value });
    // The notify arrives first; it must wait for the phase before showing.
    assert.equal(e.store.selectedDriverErrors.length, 0);
    assert.equal(e.store.selectedDriverNotifications.length, 1);
    assert.equal(e.sent.length, before);
    assert.ok(
      e.store.logs.some(
        (entry) =>
          entry.level === 'ERROR' &&
          entry.message.includes('HTTP 402 Payment Required; message=Insufficient Balance'),
      ),
    );

    const refresh = e.store.refreshAgentView();
    const evaluate = e.sent.at(-1)!;
    e.receive({
      type: 'agent.evaluate.result',
      id: evaluate.id,
      success: false,
      error: { code: 'Rejected', message: 'context refresh failed' },
    });
    await refresh;
    await e.tick();

    e.receive({
      type: 'agent.sync',
      agents: [{ ...agent, sync_payload: { phase: 'failed' } }],
    });
    assert.equal(e.store.selectedDriverErrors.length, 1);
    const error = e.store.selectedDriverErrors[0]!;
    assert.equal(error.message, value.message);
    assert.equal('quota' in error, false);
    assert.equal('title' in error, false);

    const ui = mountInfoPanel();
    try {
      await ui.settle();
      const rendered = ui.text(ui.root);
      assert.match(rendered, /HTTP 402 Payment Required; message=Insufficient Balance/);
      assert.match(rendered, /Context error · context refresh failed/);
      assert.ok(!rendered.includes('Insufficient balance / quota exhausted'));
      assert.ok(!rendered.includes('insufficient_balance_error'));
      assert.ok(!rendered.includes('Provider code'));
      assert.ok(!rendered.includes('HTTP status'));
      assert.ok(
        !ui
          .descendants(ui.root)
          .some((node) => String(node.props.class ?? '').includes('driver-alert')),
      );
      const infoErrors = ui
        .descendants(ui.root)
        .filter(
          (node) =>
            node.type === 'p' &&
            String(node.props.class ?? '').split(/\s+/).includes('info-error'),
        );
      const notice = infoErrors.find((node) => ui.text(node).includes('Insufficient Balance'))!;
      assert.ok(notice);
      assert.equal(ui.text(notice).includes('insufficient_balance_error'), false);
      const dismiss = ui
        .descendants(notice)
        .find(
          (node) =>
            node.type === 'button' && node.props['aria-label'] === 'Dismiss error',
        )!;
      assert.ok(dismiss);
      (dismiss.props.onClick as () => void)();
      await nextTick();
      await nextTick();
      assert.equal(e.store.selectedDriverErrors.length, 0);
      assert.equal(e.store.selectedDriverNotifications.length, 0);
      assert.ok(
        ui
          .descendants(ui.root)
          .some(
            (node) =>
              node.type === 'p' && ui.text(node).includes('Context error · context refresh failed'),
          ),
      );
    } finally {
      ui.unmount();
    }
  } finally {
    e.cleanup();
  }
});

test('Info tasks count down to the published deadline and show complete introduction text', async (ctx) => {
  const e = await setup();
  ctx.mock.timers.enable({ apis: ['Date', 'setTimeout'], now: 1700000000000 });
  const ui = mountInfoPanel();
  const task = (alias, output) => ({ alias, task_id: alias, call_id: alias, returned: true, output, error: null });
  const guide = '# Delegation\n' + 'full text '.repeat(120) + 'end of guide';
  const wake_at = Math.floor(Date.now() / 1000) + 3;
  const send = () => e.receive({ type: 'agent.task.sync', address, tasks: [
    task('alarm', [{ type: 'alarm', seconds: 3661, wake_at, message: 'Check run 42' }]),
    task('agent_introduce', [{ type: 'agent_introduce', description: 'Review code', guide }]),
    task('bash', ['terminal output']),
  ] });
  try {
    send();
    await ui.settle();
    const rendered = ui.text(ui.root);
    for (const expected of ['01:01:01', '00:00:03', 'Check run 42', 'Review code', guide, 'terminal output']) {
      assert.ok(rendered.includes(expected), expected);
    }
    ctx.mock.timers.tick(1000);
    await ui.settle();
    assert.ok(ui.text(ui.root).includes('00:00:02'));
    ctx.mock.timers.tick(3000);
    await ui.settle();
    assert.ok(ui.text(ui.root).includes('00:00:00'));
    e.receive({ type: 'agent.task.sync', address, tasks: [] });
    await ui.settle();
    assert.ok(!ui.text(ui.root).includes('Review code'));
  } finally {
    ui.unmount();
    e.cleanup();
  }
});

test('workbench uses wrapper naming and InfoPanel labels Wrappers', async () => {
  const e = await setup();
  try {
    assert.deepEqual(e.store.wrapperOptions, {
      options: ['workspace_write', 'read_only'],
      activated: ['workspace_write'],
      resources: agent.wrappers,
    });
    e.receive({ type: 'agent.sync', agents: [{ ...agent, wrapper: 'read_only' }] });
    assert.deepEqual(e.store.wrapperOptions.activated, ['read_only']);
    const ui = mountInfoPanel();
    try {
      await ui.settle();
      const rendered = ui.text(ui.root);
      assert.match(rendered, /Wrapper/);
      assert.match(rendered, /Wrappers/);
      assert.match(rendered, /workspace_write/);
      assert.ok(!rendered.includes('Sandbox'));
    } finally {
      ui.unmount();
    }
  } finally {
    e.cleanup();
  }
});

test('independent final notifications are not merged and render once per delivery', async () => {
  const e = await setup();
  try {
    e.receive({ type: 'agent.sync', agents: [{ ...agent, sync_payload: { phase: 'failed' } }] });
    const sameError = { type: 'error', code: 'CompactFailed', message: 'manual compact failed' };
    e.receive({ type: 'agent.driver.notify', address, value: sameError });
    e.receive({ type: 'agent.driver.notify', address, value: sameError });
    assert.equal(e.store.selectedDriverErrors.length, 2);
    assert.notEqual(e.store.selectedDriverErrors[0]!.id, e.store.selectedDriverErrors[1]!.id);

    // Different host inference ids are distinct deliveries too.
    for (const requestId of ['host-a', 'host-b']) {
      e.receive({
        type: 'agent.driver.notify',
        address,
        value: {
          type: 'error',
          code: 'ResponseStatus',
          message: 'same provider message',
          request_id: requestId,
          details: { provider_code: 'insufficient_quota' },
        },
      });
    }
    assert.equal(e.store.selectedDriverErrors.length, 4);
    assert.deepEqual(
      e.store.selectedDriverErrors.slice(-2).map((notice) => notice.request_id),
      ['host-a', 'host-b'],
    );

    // Ordinary notifications are not merged either, and never become visible errors.
    e.receive({ type: 'agent.driver.notify', address, value: { type: 'info', message: 'same info' } });
    e.receive({ type: 'agent.driver.notify', address, value: { type: 'info', message: 'same info' } });
    const infos = e.store.selectedDriverNotifications.filter(
      (notice) => (notice.value as { type?: string }).type === 'info',
    );
    assert.equal(infos.length, 2);
    assert.equal(e.store.selectedDriverErrors.length, 4);

    const ui = mountInfoPanel();
    const alertRows = () =>
      ui
        .descendants(ui.root)
        .filter(
          (node) =>
            node.type === 'p' &&
            node.props.role === 'alert' &&
            String(node.props.class ?? '').includes('info-error'),
        );
    try {
      await ui.settle();
      assert.equal(alertRows().length, 4);
      e.receive({
        type: 'agent.sync',
        agents: [{ ...agent, sync_payload: { phase: 'failed' } }],
      });
      await nextTick();
      await nextTick();
      assert.equal(alertRows().length, 4);
    } finally {
      ui.unmount();
    }
  } finally {
    e.cleanup();
  }
});

test('retry attempts only show the gray Retrying state and clear pending errors on recovery', async () => {
  const e = await setup();
  try {
    e.receive({
      type: 'agent.sync',
      agents: [{ ...agent, sync_payload: { phase: 'inference' } }],
    });
    e.receive(chunk(1, 'partial', '', 'gen-attempt-1'));
    assert.equal(e.store.visibleMessages.length, 1);
    e.receive({
      type: 'agent.driver.notify',
      address,
      value: {
        type: 'error',
        code: 'ResponseStatus',
        message: 'HTTP 500 attempt 1',
        request_id: 'gen-attempt-1',
      },
    });
    assert.equal(e.store.visibleMessages.length, 0);
    assert.equal(e.store.selectedDriverErrors.length, 0);
    e.receive({
      type: 'agent.sync',
      agents: [
        {
          ...agent,
          sync_payload: { phase: 'retry', attempt: 2, total: 5, delay_ms: 5000 },
        },
      ],
    });
    assert.equal(e.store.selectedDriverErrors.length, 0);
    assert.equal(
      conversationStatus(
        e.store.selectedSyncPayload,
        e.store.selectedAgentWorking,
        e.store.visibleMessages.at(-1),
      ),
      'Retrying 2/5',
    );

    e.receive({
      type: 'agent.sync',
      agents: [{ ...agent, sync_payload: { phase: 'inference' } }],
    });
    e.receive({
      type: 'agent.driver.notify',
      address,
      value: {
        type: 'error',
        code: 'ResponseStatus',
        message: 'HTTP 500 attempt 2',
        request_id: 'gen-attempt-2',
      },
    });
    e.receive({
      type: 'agent.sync',
      agents: [
        {
          ...agent,
          sync_payload: { phase: 'retry', attempt: 3, total: 5, delay_ms: 5000 },
        },
      ],
    });
    assert.equal(e.store.selectedDriverErrors.length, 0);

    // Recovery: neither pending retry error may survive as a false warning.
    e.receive({
      type: 'agent.sync',
      agents: [{ ...agent, sync_payload: { phase: 'inference' } }],
    });
    e.receive(chunk(1, 'answer', '', 'gen-attempt-3'));
    e.receive(full('gen-attempt-3', 'answer'));
    e.receive({
      type: 'agent.sync',
      agents: [{ ...agent, sync_payload: { phase: 'idle' } }],
    });
    assert.equal(e.store.selectedDriverErrors.length, 0);
    assert.equal(e.store.selectedDriverNotifications.length, 2);
    assert.ok(e.store.logs.filter((entry) => entry.level === 'ERROR').length >= 2);
    // A later failure without a new notify must not resurrect the old attempt.
    e.receive({ type: 'agent.sync', agents: [{ ...agent, sync_payload: { phase: 'failed' } }] });
    assert.equal(e.store.selectedDriverErrors.length, 0);
  } finally {
    e.cleanup();
  }
});

test('retry exhaustion shows only the final failure reason', async () => {
  const e = await setup();
  try {
    e.receive({
      type: 'agent.sync',
      agents: [{ ...agent, sync_payload: { phase: 'inference' } }],
    });
    e.receive({
      type: 'agent.driver.notify',
      address,
      value: {
        type: 'error',
        code: 'ResponseStatus',
        message: 'HTTP 500 attempt 1',
        request_id: 'gen-1',
      },
    });
    e.receive({
      type: 'agent.sync',
      agents: [
        {
          ...agent,
          sync_payload: { phase: 'retry', attempt: 2, total: 5, delay_ms: 5000 },
        },
      ],
    });
    assert.equal(e.store.selectedDriverErrors.length, 0);
    e.receive({
      type: 'agent.sync',
      agents: [{ ...agent, sync_payload: { phase: 'inference' } }],
    });
    e.receive({
      type: 'agent.driver.notify',
      address,
      value: {
        type: 'error',
        code: 'ResponseStatus',
        message: 'HTTP 402 Payment Required; message=Insufficient Balance',
        request_id: 'gen-final',
        details: { http_status: 402, provider_code: 'insufficient_quota' },
      },
    });
    e.receive({
      type: 'agent.sync',
      agents: [{ ...agent, sync_payload: { phase: 'failed' } }],
    });
    assert.equal(e.store.selectedDriverErrors.length, 1);
    assert.equal(
      e.store.selectedDriverErrors[0]!.message,
      'HTTP 402 Payment Required; message=Insufficient Balance',
    );
    assert.equal(e.store.selectedDriverErrors[0]!.request_id, 'gen-final');
    assert.ok(!e.store.selectedDriverErrors.some((notice) => notice.message.includes('attempt 1')));
  } finally {
    e.cleanup();
  }
});

test('error notifications only retire the matching host generation stream', async () => {
  const e = await setup();
  try {
    e.receive({
      type: 'agent.sync',
      agents: [{ ...agent, sync_payload: { phase: 'inference' } }],
    });
    e.receive(chunk(1, '', 'old reasoning', 'gen-old'));
    e.receive(chunk(1, '', 'new reasoning', 'gen-new'));
    assert.equal(e.store.visibleMessages.length, 2);

    e.receive({
      type: 'agent.driver.notify',
      address,
      value: {
        type: 'error',
        code: 'ResponseStatus',
        message: 'HTTP 402 Payment Required; message=Insufficient Balance',
        request_id: 'gen-old',
        details: { http_status: 402, provider_code: 'insufficient_quota' },
      },
    });
    assert.equal(e.store.visibleMessages.length, 1);
    assert.equal(e.store.visibleMessages[0]?.thinking, 'new reasoning');
    assert.equal(e.store.selectedDriverErrors.length, 0);

    // details.request_id is a provider id, not the host generation id.
    e.receive({
      type: 'agent.driver.notify',
      address,
      value: {
        type: 'error',
        code: 'ResponseStatus',
        message: 'provider error',
        details: { request_id: 'gen-new', provider_code: 'insufficient_quota' },
      },
    });
    assert.equal(e.store.visibleMessages.length, 1);
    assert.equal(e.store.visibleMessages[0]?.thinking, 'new reasoning');

    // A notification without a host request_id (manual compaction) does not clear any stream.
    e.receive({
      type: 'agent.driver.notify',
      address,
      value: { type: 'error', code: 'CompactFailed', message: 'manual compact failed' },
    });
    assert.equal(e.store.visibleMessages.length, 1);

    e.receive(chunk(2, 'old late', '', 'gen-old'));
    e.receive(chunk(2, 'new text', 'new reasoning', 'gen-new'));
    assert.equal(e.store.visibleMessages.length, 1);
    assert.equal(e.store.visibleMessages[0]?.content, 'new text');

    // Once the Driver settles on failed, only the latest pending reason is shown.
    e.receive({ type: 'agent.sync', agents: [{ ...agent, sync_payload: { phase: 'failed' } }] });
    assert.equal(e.store.selectedDriverErrors.length, 1);
    assert.equal(e.store.selectedDriverErrors[0]!.message, 'manual compact failed');
  } finally {
    e.cleanup();
  }
});

test('one-time final error stays visible across failed/idle, stream end and refresh', async () => {
  const second = {
    ...agent,
    address: '/demo/second',
    creator: { address: workspace, task_id: 'second-task' },
  };
  const e = await setup([ws], [agent, second]);
  try {
    e.store.selectAgent(address, workspace);
    const initial = [...e.sent].reverse().find((wire) => wire.type === 'agent.evaluate');
    if (initial) e.receive(evaluateReply(initial.id, []));
    await e.tick();
    e.receive({
      type: 'agent.sync',
      agents: [{ ...agent, sync_payload: { phase: 'inference' } }, second],
    });
    const error = {
      type: 'error',
      code: 'ResponseStatus',
      message: 'HTTP 402 Payment Required; message=Insufficient Balance',
      request_id: 'up-1',
      details: {
        http_status: 402,
        provider_code: 'insufficient_balance_error',
        provider_type: 'upstream_error',
        retryable: false,
      },
    };
    const before = e.sent.length;
    e.receive({ type: 'agent.driver.notify', address, value: error });
    assert.equal(e.store.selectedDriverErrors.length, 0);
    assert.equal(e.sent.length, before);
    e.receive({
      type: 'agent.sync',
      agents: [{ ...agent, sync_payload: { phase: 'failed' } }, second],
    });
    assert.equal(e.store.selectedDriverErrors.length, 1);
    assert.equal(e.store.selectedDriverErrors[0]?.message, error.message);
    assert.equal('quota' in e.store.selectedDriverErrors[0]!, false);

    e.receive({
      type: 'agent.sync',
      agents: [{ ...agent, sync_payload: { phase: 'idle' } }, second],
    });
    assert.equal(e.store.selectedDriverErrors.length, 1);
    e.receive({ type: 'agent.sync', agents: [{ ...agent, sync_payload: null }, second] });
    assert.equal(e.store.selectedDriverErrors.length, 1);
    const beforeRefresh = e.sent.filter((wire) => wire.type === 'agent.evaluate').length;
    const refresh = e.store.refreshAgentView();
    const evaluate = e.sent.filter((wire) => wire.type === 'agent.evaluate').at(-1)!;
    assert.equal(e.sent.filter((wire) => wire.type === 'agent.evaluate').length, beforeRefresh + 1);
    e.receive(evaluateReply(evaluate.id, [user('question')]));
    await refresh;
    assert.equal(e.store.selectedDriverErrors.length, 1);
    e.receive(chunk(1, 'answer', '', 'gen-ok'));
    e.receive(full('gen-ok', 'answer'));
    assert.equal(e.store.selectedDriverErrors.length, 1);

    // Notifications and pending state are isolated per Agent.
    e.store.selectAgent(second.address, workspace);
    assert.equal(e.store.selectedDriverErrors.length, 0);
    e.receive({
      type: 'agent.driver.notify',
      address: second.address,
      value: { type: 'error', message: 'second failed' },
    });
    e.receive({
      type: 'agent.sync',
      agents: [
        { ...agent, sync_payload: { phase: 'failed' } },
        { ...second, sync_payload: { phase: 'failed' } },
      ],
    });
    assert.equal(e.store.selectedDriverErrors.length, 1);
    assert.equal(e.store.selectedDriverErrors[0]?.message, 'second failed');
    e.store.selectAgent(address, workspace);
    assert.equal(e.store.selectedDriverErrors.length, 1);
    assert.equal(e.store.selectedDriverErrors[0]?.message, error.message);

    // Dismissal is explicit, and a later identical delivery is shown again.
    const noticeId = e.store.selectedDriverErrors[0]!.id;
    e.store.dismissDriverNotification(noticeId);
    assert.equal(e.store.selectedDriverErrors.length, 0);
    e.receive({ type: 'agent.driver.notify', address, value: error });
    assert.equal(e.store.selectedDriverErrors.length, 1);
    assert.equal(e.store.selectedDriverErrors[0]?.message, error.message);
  } finally {
    e.cleanup();
  }
});

test('failed generations drop temporary streams and never leave a Processing placeholder', async () => {
  const e = await setup();
  try {
    e.receive({
      type: 'agent.sync',
      agents: [{ ...agent, sync_payload: { phase: 'inference' } }],
    });
    e.receive(chunk(1, '', 'partial reasoning', 'gen-failed'));
    assert.equal(e.store.visibleMessages.length, 1);
    e.receive({
      type: 'agent.driver.notify',
      address,
      value: {
        type: 'error',
        code: 'ResponseStatus',
        message: 'HTTP 402 Payment Required; message=Insufficient Balance',
        request_id: 'gen-failed',
        details: { http_status: 402 },
      },
    });
    assert.equal(e.store.visibleMessages.length, 0);
    assert.equal(e.store.selectedDriverErrors.length, 0);
    e.receive({
      type: 'agent.sync',
      agents: [{ ...agent, sync_payload: { phase: 'failed' } }],
    });
    assert.equal(e.store.selectedDriverErrors.length, 1);
    assert.equal(
      conversationStatus(
        e.store.selectedSyncPayload,
        e.store.selectedAgentWorking,
        e.store.visibleMessages.at(-1),
      ),
      '',
    );
    e.receive(chunk(2, 'late text', '', 'gen-failed'));
    assert.equal(e.store.visibleMessages.length, 0);
  } finally {
    e.cleanup();
  }
});

test('one-time error notifications are cleared and not replayed after reconnect', async () => {
  const e = await setup();
  try {
    e.receive({
      type: 'agent.sync',
      agents: [{ ...agent, sync_payload: { phase: 'inference' } }],
    });
    e.receive({
      type: 'agent.driver.notify',
      address,
      value: { type: 'error', code: 'ResponseStatus', message: 'Insufficient Balance' },
    });
    e.receive({ type: 'agent.sync', agents: [{ ...agent, sync_payload: { phase: 'failed' } }] });
    assert.equal(e.store.selectedDriverErrors.length, 1);
    // Leave a pending retry error as well; reconnect must drop both.
    e.receive({ type: 'agent.sync', agents: [{ ...agent, sync_payload: { phase: 'inference' } }] });
    e.receive({
      type: 'agent.driver.notify',
      address,
      value: { type: 'error', code: 'ResponseStatus', message: 'pending retry error' },
    });
    const mark = e.sent.length;
    e.sockets[0]!.onclose?.();
    assert.equal(e.store.selectedDriverErrors.length, 0);
    assert.equal(e.store.selectedDriverNotifications.length, 0);
    e.store.connect();
    e.sockets.at(-1)!.onopen?.();
    e.receive({
      type: 'connection.register.result',
      id: e.sent.at(mark)!.id,
      success: true,
      client: { name: 'webui-test', client_type: 'webui' },
    });
    e.receive({
      type: 'workspace.res',
      id: e.sent.slice(mark).find((wire) => wire.type === 'workspace.req')!.id,
      success: true,
      workspaces: [ws],
    });
    e.receive({
      type: 'agent.res',
      id: e.sent.slice(mark).find((wire) => wire.type === 'agent.req')!.id,
      success: true,
      agents: [agent],
    });
    assert.equal(e.store.selectedDriverErrors.length, 0);
    assert.equal(e.store.selectedDriverNotifications.length, 0);
    // Old pending errors are gone and cannot surface on a later failed phase.
    e.receive({ type: 'agent.sync', agents: [{ ...agent, sync_payload: { phase: 'failed' } }] });
    assert.equal(e.store.selectedDriverErrors.length, 0);
    assert.ok(
      !e.sent.slice(mark).some((wire) => wire.type === 'agent.message.send' || wire.type.startsWith('agent.block.')),
    );
  } finally {
    e.cleanup();
  }
});

test('sync payload and one-off notifications stay separate and clear on reconnect', async () => {
  const e = await setup();
  try {
    e.receive({ type: 'agent.sync', agents: [{ ...agent, sync_payload: { phase: 'retry', attempt: 2, total: 5, delay_ms: 5000 } }] });
    assert.equal(syncPayloadLabel(e.store.selectedSyncPayload), 'Retrying 2/5 · 5s');
    e.receive({
      type: 'agent.driver.notify',
      address,
      value: { type: 'error', code: 'RequestBodyTooLarge', message: 'HTTP 413', request_id: 'r1' },
    });
    assert.equal(e.store.selectedDriverNotifications.length, 1);
    assert.equal(e.store.selectedDriverErrors.length, 0);
    const id = e.store.selectedDriverNotifications[0]!.id;
    e.store.dismissDriverNotification(id);
    assert.equal(e.store.selectedDriverNotifications.length, 0);
    e.receive({ type: 'agent.driver.notify', address, value: { type: 'error', message: 'boom' } });
    assert.equal(e.store.selectedDriverNotifications.length, 1);
    assert.equal(e.store.selectedDriverErrors.length, 0);
    e.receive({ type: 'agent.sync', agents: [{ ...agent, sync_payload: null }] });
    assert.equal(e.store.selectedSyncPayload, null);
    assert.equal(syncPayloadLabel(e.store.selectedSyncPayload), '');
    e.receive({ type: 'agent.sync', agents: [{ ...agent, sync_payload: { phase: 'failed' } }] });
    assert.equal(e.store.selectedDriverErrors.length, 0);
    e.store.disconnect();
    assert.equal(e.store.selectedDriverNotifications.length, 0);
    assert.equal(e.store.selectedDriverErrors.length, 0);
  } finally {
    e.cleanup();
  }
});

test('same-address agent replacement clears memory, stream, notification and usage state', async () => {
  const e = await setup();
  try {
    e.receive(blockSync(1));
    const refresh = e.store.refreshAgentView();
    const viewWire = e.sent.at(-1)!;
    e.receive(evaluateReply(viewWire.id, [user('old instance')]));
    await refresh;
    e.receive(chunk(1, 'partial', '', 'gen-1'));
    e.receive({ type: 'agent.driver.notify', address, value: { type: 'error', message: 'old error' } });
    const pending = e.store.refreshAgentView();
    const stale = e.sent.at(-1)!;
    assert.equal(stale.type, 'agent.evaluate');
    const replacement = { ...agent, creator: { ...agent.creator, task_id: 'task:replacement' } };
    e.receive({ type: 'agent.sync', agents: [replacement] });
    assert.equal(e.store.visibleMessages.length, 0);
    assert.equal(e.store.selectedDriverNotifications.length, 0);
    assert.equal(e.store.selectedDriverErrors.length, 0);
    assert.equal(e.store.selectedMemoryView?.messages.length, 0);
    assert.equal(e.store.selectedCanContinue, false);
    await assert.rejects(e.store.continueAgent(), /not available/);
    const fresh = [...e.sent].reverse().find((x) => x.type === 'agent.evaluate')!;
    assert.notEqual(fresh.id, stale.id);
    // The stale request id must not populate the new instance view.
    e.receive(evaluateReply(stale.id, [assistant('stale answer')]));
    await pending;
    assert.equal(e.store.visibleMessages.length, 0);
    e.receive(evaluateReply(fresh.id, [user('new instance')]));
    await e.tick();
    assert.equal(e.store.visibleMessages[0]?.content, 'new instance');
  } finally {
    e.cleanup();
  }
});

test('agent usage queries the selected identity and keeps the highest revision', async () => {
  const e = await setup();
  try {
    const usageWire = [...e.sent].reverse().find((x) => x.type === 'agent.usage.req')!;
    e.receive({
      type: 'agent.usage.res',
      id: usageWire.id,
      success: true,
      address,
      revision: 5,
      usage: usageSnapshot(150, 30, 40, 100, 3),
    });
    assert.equal(e.store.selectedAgentUsage?.revision, 5n);
    e.receive({
      type: 'agent.usage.sync',
      address,
      revision: 9,
      usage: usageSnapshot(170, 35, 40, 120, 4),
    });
    assert.equal(e.store.selectedAgentUsage?.revision, 9n);
    e.receive({
      type: 'agent.usage.sync',
      address,
      revision: 12,
      usage: usageSnapshot(200, 40, 40, 150, 6),
    });
    assert.equal(e.store.selectedAgentUsage?.revision, 12n);
    e.receive({
      type: 'agent.usage.sync',
      address,
      revision: 11,
      usage: usageSnapshot(170, 35, 40, 120, 4),
    });
    assert.equal(e.store.selectedAgentUsage?.revision, 12n);
    e.store.selectAgent(null);
    assert.equal(e.store.selectedAgentUsage, null);
    e.store.selectAgent(address);
    await e.tick();
    const nextWire = [...e.sent].reverse().find((x) => x.type === 'agent.usage.req')!;
    e.receive({
      type: 'agent.usage.res',
      id: nextWire.id,
      success: true,
      address,
      revision: 1,
      usage: usageSnapshot(1, 0, 0, 1, 1),
    });
    assert.equal(e.store.selectedAgentUsage?.revision, 1n);
  } finally {
    e.cleanup();
  }
});

test('agent usage failure keeps the snapshot and reports the error', async () => {
  const e = await setup();
  try {
    const usageWire = [...e.sent].reverse().find((x) => x.type === 'agent.usage.req')!;
    e.receive({
      type: 'agent.usage.res',
      id: usageWire.id,
      success: true,
      address,
      revision: 3,
      usage: usageSnapshot(),
    });
    const retry = e.store.selectedAgentUsage;
    e.receive({ type: 'agent.usage.sync', address, revision: 3, usage: usageSnapshot() });
    assert.equal(e.store.selectedAgentUsage?.revision, 3n);
    assert.equal(e.store.selectedAgentUsageError, '');
    e.store.selectAgent(null);
    e.store.selectAgent(address);
    const query = [...e.sent].reverse().find((x) => x.type === 'agent.usage.req')!;
    e.receive({
      type: 'agent.usage.res',
      id: query.id,
      success: false,
      address,
      error: { code: 'StorageMissing', message: 'Agent storage is missing' },
    });
    assert.equal(e.store.selectedAgentUsage, null);
    assert.equal(e.store.selectedAgentUsageError, 'Agent storage is missing');
    assert.ok(retry);
  } finally {
    e.cleanup();
  }
});

test('lifetime usage metrics use the reported-cache denominator and lossless integers', async () => {
  const usage = {
    input_tokens: 150n,
    output_tokens: 30n,
    cache_hit_tokens: 40n,
    cache_reported_input_tokens: 100n,
    inference_count: 3n,
  };
  assert.equal(cacheHitRate(40n, 100n)?.value, '40.0%');
  assert.equal(cacheHitRate(40n, 0n)?.known, false);
  assert.equal(compactTokenNumber(129_000_000_000n), '129b');
  const metrics = usageMetrics(usage);
  assert.deepEqual(
    metrics.map((item) => [item.label, item.value]),
    [
      ['In', '150'],
      ['Out', '30'],
      ['Cached', '40'],
      ['Hit', '40.0%'],
      ['Calls', '3'],
    ],
  );
});

test('process groups collapse tags without requiring message error types', async () => {
  const base = {
    id: '',
    workspaceKey: workspace,
    agent: address,
    timestamp: 0,
    kind: 'message',
    payload: null,
    source: null,
    messageType: 'assistant',
    sequence: null,
    toolCallId: null,
    toolName: null,
  };
  const messages = [
    {
      ...base,
      key: 'a',
      role: 'assistant' as const,
      thinking: '',
      content: 'partial',
      toolCalls: [],
      failed: false,
      tag: { token: 'group-1', compact: {} },
    },
    {
      ...base,
      key: 'b',
      role: 'assistant' as const,
      thinking: '',
      content: 'summary',
      toolCalls: [],
      failed: false,
      tag: { token: 'group-1', failed: {} },
    },
    {
      ...base,
      key: 'c',
      role: 'user' as const,
      thinking: '',
      content: 'plain',
      toolCalls: [],
      failed: false,
    },
  ];
  const grouped = groupProcessEntries(messages);
  assert.equal(grouped[0]?.role, 'tag');
  assert.equal(grouped[0]?.tagGroup?.status, 'failed');
  assert.equal(grouped[0]?.tagGroup?.entries.length, 2);
  assert.equal(grouped.filter((entry) => entry.role === 'assistant').length, 2);
  assert.equal(grouped.at(-1)?.content, 'plain');
});

test('forwarding preserves extension and unrelated tags on standard messages', async () => {
  const message = {
    type: 'assistant' as const,
    content: 'answer',
    tool_calls: [],
    tag: { token: 'g', custom: [1, { a: null }] },
    extension: { vendor: { opaque: true } },
  };
  assert.equal(isAgentMessage(message), true);
  assert.equal(isRequestAgentMessage(message), true);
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
  const text = (node: Host): string => node.text + node.children.map(text).join('');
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
    wrapper: 'workspace_write',
    tools: ['read_file'],
    wrappers: ['workspace_write', 'read_only'],
    model: agent.model,
    error: null,
    sync_payload: null,
  };
  const temporaryAddress = '/demo/temp-1';
  const stoppedRegistration: WorkspaceSnapshot['agents'][number] = {
    id: 'stopped-1',
    parent_node: workspace,
    node_name: 'idle',
    alias: 'Idle Agent',
    category: 'normal',
    tool_path: '/tools/assistant/main.lua',
    tool_arguments: {},
    previous_node_name: null,
    previous_alias: null,
    database: { version: 11, current_version: 12, status: 'upgrade_required' },
  };
  const temporaryWorkspace: WorkspaceSnapshot = {
    ...ws,
    agents: [
      ...ws.agents,
      stoppedRegistration,
      {
        id: 'temp-1',
        parent_node: workspace,
        node_name: null,
        alias: 'Subagent',
        category: 'temporary',
        tool_path: '/tools/subagent/main.lua',
        tool_arguments: {},
        previous_node_name: null,
        previous_alias: null,
        database: { version: 12, current_version: 12, status: 'compatible' },
      },
      {
        id: 'archived-1',
        parent_node: workspace,
        node_name: null,
        alias: 'Archived Agent',
        category: 'archived',
        tool_path: '/tools/archive/main.lua',
        tool_arguments: {},
        previous_node_name: null,
        previous_alias: null,
        database: { version: 12, current_version: 12, status: 'compatible' },
      },
    ],
  };
  const temporaryState: AgentState = {
    ...state,
    agent: temporaryAddress,
    creator: { address: workspace, task_id: 'task:subagent-1' },
  };
  const model = buildWorkspaceSidebar(
    [temporaryWorkspace],
    [state, temporaryState],
    workspace,
    address,
  );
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
        onExportAgent: (...args: unknown[]) => events.push(args),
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
    assert.match(String(button.props.title), / · normal · /);
    const actions = nodes.filter(
      (node) => node.type === 'button' && String(node.props.class).includes('tree-action'),
    );
    assert.ok(actions.some((action) => action.props.title === 'Stop agent'));
    assert.ok(!/New workspace|New session|Rename|Delete|Refresh/.test(text(root)));
    // Archived registrations are not part of the normal sidebar.
    assert.equal(
      model.workspaces[0]?.agents.some((agent) => agent.registrationId === 'archived-1'),
      false,
    );
    assert.ok(!text(root).includes('Archived Agent'));
    // The visible Temporary marker is exactly the neutral lowercase `tmp`.
    const flags = nodes.filter((node) => String(node.props.class).includes('tree-flag'));
    assert.deepEqual(flags.map(text), ['tmp']);
    const temporaryFlag = flags[0]!;
    assert.equal(text(temporaryFlag), 'tmp');
    assert.ok(!/error|danger/.test(String(temporaryFlag.props.class)));
    const temporaryButton = nodes.find(
      (node) =>
        node.type === 'button' &&
        String(node.props.class).includes('tree-main--agent') &&
        String(node.props.title).includes('Temporary'),
    )!;
    assert.ok(temporaryButton);
    const temporaryActions = descendants(temporaryButton.parent!).filter(
      (node) => node.type === 'button' && String(node.props.class).includes('tree-action'),
    );
    assert.ok(temporaryActions.some((action) => action.props.title === 'Stop agent'));
    assert.ok(temporaryActions.some((action) => action.props.title === 'Agent actions'));
    (temporaryButton.props.onClick as () => void)();
    assert.deepEqual(events[1], [temporaryAddress, workspace]);

    const stoppedButton = nodes.find(
      (node) =>
        node.type === 'button' &&
        String(node.props.class).includes('tree-main--agent') &&
        String(node.props.title).includes('/demo/idle'),
    )!;
    assert.ok(stoppedButton);
    const stoppedActions = descendants(stoppedButton.parent!).filter(
      (node) => node.type === 'button' && String(node.props.class).includes('tree-action'),
    );
    const stoppedMenuButton = stoppedActions.find(
      (action) => action.props.title === 'Agent actions',
    )!;
    (stoppedMenuButton.props.onClick as () => void)();
    await nextTick();
    const exportButton = descendants(stoppedButton.parent!).find(
      (node) => node.type === 'button' && text(node).includes('Export agent'),
    )!;
    assert.ok(exportButton);
    (exportButton.props.onClick as () => void)();
    assert.deepEqual(events.at(-1), [workspace, 'stopped-1', 'Idle Agent']);

    const runningMenuButton = descendants(button.parent!).find(
      (node) => node.type === 'button' && node.props.title === 'Agent actions',
    )!;
    (runningMenuButton.props.onClick as () => void)();
    await nextTick();
    assert.equal(
      descendants(button.parent!).some(
        (node) => node.type === 'button' && text(node).includes('Export agent'),
      ),
      false,
    );
  } finally {
    app.unmount();
  }
});

test('the sidebar warns about incompatible databases and upgrades only what the host can migrate', async () => {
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
  const text = (node: Host): string => node.text + node.children.map(text).join('');
  const renderer = createRenderer<Host, Host>({
    createElement: (type) => new Host(type),
    createText: (value) => Object.assign(new Host('text'), { text: value }),
    createComment: (value) => Object.assign(new Host('comment'), { text: value }),
    setText: (node, value) => {
      node.text = value;
    },
    setElementText: (node, value) => {
      node.text = value;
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
  const row = (name: string, database: unknown, running: boolean) => ({
    key: `${workspace}/${name}`,
    id: `${workspace}/${name}`,
    name,
    driver: '/tools/assistant/main.lua',
    status: running ? 'running' : 'stopped',
    reason: '',
    active: false,
    depth: 0,
    creator: null,
    children: [],
    category: 'normal' as const,
    nodeName: name,
    registrationId: `reg-${name}`,
    running,
    database,
  });
  const model = {
    selectedKey: workspace,
    workspaces: [
      {
        key: workspace,
        name: 'Demo',
        path: workspace,
        address: workspace,
        projectRoot: '/project',
        status: 'stopped',
        lifecycle: 'running',
        reason: '',
        active: true,
        expanded: true,
        agents: [
          row('assistant', { version: 12, current_version: 12, status: 'compatible' }, true),
          row('idle', { version: 11, current_version: 12, status: 'upgrade_required' }, false),
          row('future', { version: 14, current_version: 12, status: 'newer' }, false),
          row('unknown', { version: null, current_version: 12, status: 'upgrade_required' }, false),
          row('running-old', { version: 11, current_version: 12, status: 'upgrade_required' }, true),
        ],
      },
    ],
  };
  const events: unknown[][] = [];
  const root = new Host('root');
  const app = renderer.createApp({
    render: () =>
      h(SidebarTree, {
        model,
        pending: false,
        offline: false,
        onStartAgent: (...args: unknown[]) => events.push(['start', ...args]),
        onUpgradeDatabase: (...args: unknown[]) => events.push(['upgrade', ...args]),
      }),
  });
  try {
    app.mount(root);
    await nextTick();
    const nodes = descendants(root);
    const warnings = nodes.filter((node) =>
      String(node.props.class ?? '').includes('tree-database-warning'),
    );
    // Only incompatible databases are flagged, and the tooltip carries the versions.
    assert.deepEqual(
      warnings.map((node) => node.props.title),
      [
        'Database v11 needs an upgrade to v12',
        'Database v14 is newer than this host (v12)',
        'The database version could not be read',
        'Database v11 needs an upgrade to v12',
      ],
    );
    const rowOf = (name: string) =>
      nodes.find(
        (node) =>
          node.type === 'button' &&
          String(node.props.class).includes('tree-main--agent') &&
          text(node).includes(name),
      )!;
    const menuOf = async (name: string) => {
      const button = rowOf(name);
      const menu = descendants(button.parent!).find(
        (node) => node.type === 'button' && node.props.title === 'Agent actions',
      )!;
      (menu.props.onClick as () => void)();
      await nextTick();
      return descendants(button.parent!).filter((node) => node.type === 'button');
    };
    // A compatible row carries no warning.
    assert.equal(
      descendants(rowOf('assistant').parent!).some((node) =>
        String(node.props.class ?? '').includes('tree-database-warning'),
      ),
      false,
    );
    // Start is still reported: the shell decides what an incompatible start means.
    const idleStart = descendants(rowOf('idle').parent!).find(
      (node) => node.type === 'button' && node.props.title === 'Start agent',
    )!;
    (idleStart.props.onClick as () => void)();
    assert.deepEqual(events[0], ['start', workspace, 'idle']);

    const idleMenu = await menuOf('idle');
    const upgrade = idleMenu.find((node) => text(node).includes('Upgrade database'))!;
    assert.ok(upgrade);
    (upgrade.props.onClick as () => void)();
    assert.deepEqual(events.at(-1), ['upgrade', workspace, 'reg-idle']);

    // A newer database, an unreadable version and a running Agent offer no upgrade.
    for (const name of ['assistant', 'future', 'unknown', 'running-old']) {
      const items = await menuOf(name);
      assert.equal(
        items.some((node) => text(node).includes('Upgrade database')),
        false,
        name,
      );
    }
  } finally {
    app.unmount();
  }
});

test('workspace, resource and agent replies preserve absolute server paths across platforms', () => {
  const parse = (type, body) =>
    parseServerMessage(JSON.stringify({ type, id: 'paths', success: true, ...body }));
  const snapshot = (root) => parse('workspace.res', {
    workspaces: [{ ...ws, project_root: root, agents: [{ ...ws.agents[0], tool_path: root }] }],
  });
  const driver = (path) => parse('resource.res', {
    resources: [{
      type: 'driver', address: 'driver:margatroid/assistant:dev', scope: 'margatroid',
      name: 'assistant', tag: 'dev', path, tool_path: path,
    }],
  });
  const runtime = (script_path) => parse('agent.res', {
    agents: [{ ...agent, tools: [{ ...agent.tools[0], script_path }] }],
  });
  for (const root of [
    '/home/user/project', String.raw`C:\Users\测试 目录`, 'd:/src', String.raw`\\?\C:\src`,
    String.raw`\\host\share\src`, String.raw`\\?\UNC\host\share\src`,
  ]) {
    assert.equal(snapshot(root)?.workspaces[0].project_root, root);
    assert.equal(driver(root)?.resources[0].tool_path, root);
    assert.equal(runtime(root)?.agents[0].tools[0].script_path, root);
  }
  for (const root of ['', 'relative', 'C:relative', '/a/../b', String.raw`C:\a\..\b`,
    String.raw`\\host`, String.raw`\\?\UNC\host`, 'C:/a\nb']) {
    assert.equal(snapshot(root), null, root);
    assert.equal(driver(root), null, root);
    assert.equal(runtime(root), null, root);
  }
});
