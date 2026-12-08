export const MODEL_PROVIDERS = [
  'openai',
  'anthropic',
  'deepseek',
  'openrouter',
  'azure',
  'codex',
  'google',
  'vertex',
  'bedrock',
  'mistral',
  'pi',
] as const;
export type ModelProvider = (typeof MODEL_PROVIDERS)[number];

export const MODEL_API_TYPES = [
  'chat_completions',
  'messages',
  'responses',
  'generate_content',
  'converse',
  'pi_messages',
] as const;
export type ModelApiType = (typeof MODEL_API_TYPES)[number];

export interface ModelRoute {
  id: string;
  model: string;
  provider: string;
  apiType: string;
  baseUrl: string;
  apiKey: string;
  contextWindow: string;
  thinking: string;
  reasoningEffort: string;
  providerConfig: Record<string, unknown> | null;
  /** Editor-only JSON projection of providerConfig. */
  providerConfigText: string;
  providerConfigJsonError?: string | null;
  /** Unknown route-level fields retained for a lossless save. */
  extra: Record<string, unknown>;
}

export interface ModelRouteOption {
  id: string;
  model: string | null;
}

const API_TYPES_BY_PROVIDER: Record<string, readonly string[]> = {
  openai: ['chat_completions', 'responses'],
  anthropic: ['messages'],
  deepseek: ['chat_completions', 'messages', 'responses'],
  openrouter: ['chat_completions', 'messages', 'responses'],
  azure: ['responses'],
  codex: ['responses'],
  google: ['generate_content'],
  vertex: ['generate_content'],
  bedrock: ['converse'],
  mistral: ['chat_completions'],
  pi: ['pi_messages'],
};

const SIMPLE_PROVIDERS = new Set(['openai', 'anthropic', 'deepseek', 'openrouter']);
const KNOWN_ROUTE_FIELDS = new Set([
  'id',
  'model',
  'provider',
  'api_type',
  'base_url',
  'api_key',
  'context_window',
  'thinking',
  'reasoning_effort',
  'provider_config',
]);

export function supportedApiTypes(provider: string): readonly string[] {
  return API_TYPES_BY_PROVIDER[provider] ?? MODEL_API_TYPES;
}

export function providerSupports(provider: string, apiType: string): boolean {
  return supportedApiTypes(provider).includes(apiType);
}

export function providerNeedsConfig(provider: string): boolean {
  return !SIMPLE_PROVIDERS.has(provider);
}

function isObject(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

function stripComment(value: string): string {
  let quote: string | null = null;
  for (let index = 0; index < value.length; index += 1) {
    const char = value[index];
    if (quote) {
      if (char === '\\' && quote === '"') index += 1;
      else if (char === quote) quote = null;
    } else if (char === '"' || char === "'") quote = char;
    else if (char === '#') return value.slice(0, index);
  }
  return value;
}

function splitTopLevel(value: string, separator: string): string[] {
  const parts: string[] = [];
  let quote: string | null = null;
  let square = 0;
  let curly = 0;
  let start = 0;
  for (let index = 0; index < value.length; index += 1) {
    const char = value[index]!;
    if (quote) {
      if (char === '\\' && quote === '"') index += 1;
      else if (char === quote) quote = null;
      continue;
    }
    if (char === '"' || char === "'") quote = char;
    else if (char === '[') square += 1;
    else if (char === ']') square -= 1;
    else if (char === '{') curly += 1;
    else if (char === '}') curly -= 1;
    else if (char === separator && square === 0 && curly === 0) {
      parts.push(value.slice(start, index).trim());
      start = index + 1;
    }
  }
  parts.push(value.slice(start).trim());
  return parts.filter(Boolean);
}

function findTopLevelEquals(value: string): number {
  let quote: string | null = null;
  let square = 0;
  let curly = 0;
  for (let index = 0; index < value.length; index += 1) {
    const char = value[index]!;
    if (quote) {
      if (char === '\\' && quote === '"') index += 1;
      else if (char === quote) quote = null;
      continue;
    }
    if (char === '"' || char === "'") quote = char;
    else if (char === '[') square += 1;
    else if (char === ']') square -= 1;
    else if (char === '{') curly += 1;
    else if (char === '}') curly -= 1;
    else if (char === '=' && square === 0 && curly === 0) return index;
  }
  return -1;
}

function valueComplete(value: string): boolean {
  let quote: string | null = null;
  let square = 0;
  let curly = 0;
  for (let index = 0; index < value.length; index += 1) {
    const char = value[index]!;
    if (quote) {
      if (char === '\\' && quote === '"') index += 1;
      else if (char === quote) quote = null;
      continue;
    }
    if (char === '"' || char === "'") quote = char;
    else if (char === '[') square += 1;
    else if (char === ']') square -= 1;
    else if (char === '{') curly += 1;
    else if (char === '}') curly -= 1;
  }
  return quote === null && square <= 0 && curly <= 0;
}

function parseTomlValue(raw: string): unknown {
  const value = raw.trim();
  if (!value) return null;
  if (value.startsWith('"""') && value.endsWith('"""'))
    return value.slice(3, -3).replace(/\\\n/gu, '');
  if (value.startsWith("'''") && value.endsWith("'''")) return value.slice(3, -3);
  if (value.startsWith('"')) {
    try {
      return JSON.parse(value) as string;
    } catch {
      return value.slice(1, -1);
    }
  }
  if (value.startsWith("'") && value.endsWith("'")) return value.slice(1, -1);
  if (value === 'true') return true;
  if (value === 'false') return false;
  if (/^[+-]?\d[\d_]*$/u.test(value)) return Number(value.replaceAll('_', ''));
  if (/^[+-]?(?:\d[\d_]*)?\.\d[\d_]*(?:[eE][+-]?\d+)?$/u.test(value))
    return Number(value.replaceAll('_', ''));
  if (value.startsWith('[') && value.endsWith(']')) {
    const body = value.slice(1, -1).trim();
    if (!body) return [];
    return splitTopLevel(body, ',').map(parseTomlValue);
  }
  if (value.startsWith('{') && value.endsWith('}')) {
    const body = value.slice(1, -1).trim();
    const object: Record<string, unknown> = {};
    if (!body) return object;
    for (const entry of splitTopLevel(body, ',')) {
      const equals = findTopLevelEquals(entry);
      if (equals < 0) continue;
      object[entry.slice(0, equals).trim()] = parseTomlValue(entry.slice(equals + 1));
    }
    return object;
  }
  return value;
}

function ensurePath(root: Record<string, unknown>, path: string[]): Record<string, unknown> {
  let cursor = root;
  for (const part of path) {
    if (!isObject(cursor[part])) cursor[part] = {};
    cursor = cursor[part] as Record<string, unknown>;
  }
  return cursor;
}

function assign(root: Record<string, unknown>, key: string, value: unknown) {
  const path = key.split('.');
  ensurePath(root, path.slice(0, -1))[path[path.length - 1]!] = value;
}

function parseDocument(content: string): Record<string, unknown> {
  const root: Record<string, unknown> = {};
  let table = root;
  let model: Record<string, unknown> | null = null;
  const lines = content.split(/\r?\n/u);
  for (let lineIndex = 0; lineIndex < lines.length; lineIndex += 1) {
    const line = stripComment(lines[lineIndex]!).trim();
    if (!line) continue;
    if (line.startsWith('[[') && line.endsWith(']]')) {
      if (line !== '[[models]]') continue;
      model = {};
      if (!Array.isArray(root.models)) root.models = [];
      (root.models as Record<string, unknown>[]).push(model);
      table = model;
      continue;
    }
    if (line.startsWith('[') && line.endsWith(']')) {
      const path = line.slice(1, -1).trim().split('.');
      if (path[0] === 'models' && model) table = ensurePath(model, path.slice(1));
      else table = ensurePath(root, path);
      continue;
    }
    let statement = line;
    while (!valueComplete(statement) && lineIndex + 1 < lines.length) {
      lineIndex += 1;
      statement += `\n${stripComment(lines[lineIndex]!).trim()}`;
    }
    const equals = findTopLevelEquals(statement);
    if (equals < 0) continue;
    assign(table, statement.slice(0, equals).trim(), parseTomlValue(statement.slice(equals + 1)));
  }
  return root;
}

function routeFromObject(value: Record<string, unknown>): ModelRoute {
  const providerConfig = isObject(value.provider_config) ? value.provider_config : null;
  const extra: Record<string, unknown> = {};
  for (const [key, item] of Object.entries(value)) {
    if (!KNOWN_ROUTE_FIELDS.has(key)) extra[key] = item;
  }
  return {
    id: typeof value.id === 'string' ? value.id : '',
    model: typeof value.model === 'string' ? value.model : '',
    provider: typeof value.provider === 'string' ? value.provider : 'openai',
    apiType: typeof value.api_type === 'string' ? value.api_type : 'chat_completions',
    baseUrl: typeof value.base_url === 'string' ? value.base_url : '',
    apiKey: typeof value.api_key === 'string' ? value.api_key : '',
    contextWindow: typeof value.context_window === 'string' ? value.context_window : '1m',
    thinking: typeof value.thinking === 'string' ? value.thinking : '',
    reasoningEffort: typeof value.reasoning_effort === 'string' ? value.reasoning_effort : '',
    providerConfig,
    providerConfigText: providerConfig ? JSON.stringify(providerConfig, null, 2) : '',
    extra,
  };
}

export function parseModelConfig(content: string | null): ModelRoute[] {
  if (!content) return [];
  const root = parseDocument(content);
  const models = Array.isArray(root.models) ? root.models : [];
  return models.filter(isObject).map(routeFromObject);
}

export function parseModelRoutes(content: string | null): ModelRouteOption[] {
  return parseModelConfig(content)
    .filter((route) => route.id)
    .map((route) => ({ id: route.id, model: route.model || null }));
}

function formatValue(value: unknown): string | null {
  if (value === undefined || value === null) return null;
  if (typeof value === 'string') return JSON.stringify(value);
  if (typeof value === 'number') return Number.isFinite(value) ? String(value) : null;
  if (typeof value === 'boolean') return value ? 'true' : 'false';
  if (Array.isArray(value)) {
    const items = value.map(formatValue).filter((item): item is string => item !== null);
    return `[${items.join(', ')}]`;
  }
  if (isObject(value)) {
    const fields = Object.entries(value)
      .map(([key, item]) => {
        const rendered = formatValue(item);
        return rendered === null ? '' : `${key} = ${rendered}`;
      })
      .filter(Boolean);
    return `{ ${fields.join(', ')} }`;
  }
  return null;
}

function emitTable(object: Record<string, unknown>, path: string, lines: string[]) {
  const scalars: string[] = [];
  const tables: [string, Record<string, unknown>][] = [];
  for (const [key, value] of Object.entries(object)) {
    if (isObject(value)) tables.push([key, value]);
    else {
      const rendered = formatValue(value);
      if (rendered !== null) scalars.push(`${key} = ${rendered}`);
    }
  }
  if (scalars.length) lines.push(`[${path}]`, ...scalars, '');
  for (const [key, value] of tables) emitTable(value, `${path}.${key}`, lines);
}

export function serializeModelConfig(routes: ModelRoute[]): string {
  if (!routes.length) return 'models = []\n';
  const lines: string[] = [];
  for (const route of routes) {
    lines.push('[[models]]');
    const fields: [string, unknown][] = [
      ['id', route.id],
      ['model', route.model],
      ['provider', route.provider],
      ['api_type', route.apiType],
      ['base_url', route.baseUrl],
      ['api_key', route.apiKey || undefined],
      ['context_window', route.contextWindow || '1m'],
      ['thinking', route.thinking || undefined],
      ['reasoning_effort', route.reasoningEffort || undefined],
    ];
    for (const [key, value] of fields) {
      const rendered = formatValue(value);
      if (rendered !== null) lines.push(`${key} = ${rendered}`);
    }
    for (const [key, value] of Object.entries(route.extra)) {
      const rendered = formatValue(value);
      if (rendered !== null) lines.push(`${key} = ${rendered}`);
    }
    lines.push('');
    if (route.providerConfig && Object.keys(route.providerConfig).length)
      emitTable(route.providerConfig, 'models.provider_config', lines);
  }
  return `${lines.join('\n').trim()}\n`;
}

function isControl(value: string): boolean {
  return [...value].some((char) => {
    const code = char.codePointAt(0) ?? 0;
    return code < 0x20 || code === 0x7f;
  });
}

function parseContextWindow(value: string): number | null {
  const match = /^([1-9]\d*)([kmbt])$/iu.exec(value.trim());
  if (!match) return null;
  const multiplier = {
    k: 1_000,
    m: 1_000_000,
    b: 1_000_000_000,
    t: 1_000_000_000_000,
  }[match[2]!.toLowerCase() as 'k' | 'm' | 'b' | 't'];
  const parsed = Number(match[1]);
  if (!Number.isSafeInteger(parsed)) return null;
  const total = parsed * multiplier;
  return total > 0 && total <= 9_223_372_036_854_775_807 ? total : null;
}

export function thinkingOptions(route: ModelRoute): string[] {
  if (
    route.provider === 'openai' ||
    (route.provider === 'openrouter' && route.apiType === 'chat_completions') ||
    route.provider === 'azure' ||
    route.provider === 'codex'
  )
    return ['', 'enabled', 'disabled'];
  if (route.provider === 'anthropic') return ['', 'enabled', 'disabled', 'adaptive'];
  if (route.provider === 'deepseek' && route.apiType === 'chat_completions')
    return ['', 'enabled', 'disabled'];
  if (route.provider === 'mistral') return ['', 'enabled', 'reasoning', 'disabled', 'off'];
  return [''];
}

export function effortOptions(route: ModelRoute): string[] {
  if (
    route.provider === 'openai' ||
    (route.provider === 'openrouter' && route.apiType === 'chat_completions') ||
    route.provider === 'azure' ||
    route.provider === 'codex'
  )
    return ['', 'none', 'minimal', 'low', 'medium', 'high', 'xhigh'];
  if (route.provider === 'anthropic') return ['', 'low', 'medium', 'high', 'max'];
  if (route.provider === 'deepseek' && route.apiType === 'chat_completions')
    return ['', 'high', 'max'];
  if (route.provider === 'mistral') return ['', 'none', 'low', 'medium', 'high', 'max'];
  if (route.provider === 'pi') return ['', 'minimal', 'low', 'medium', 'high', 'xhigh', 'max'];
  return [''];
}

export function validateModelRoute(route: ModelRoute): string | null {
  if (!route.id.trim() || new TextEncoder().encode(route.id).length > 256 || isControl(route.id))
    return 'Route id must be 1–256 bytes and contain no control characters.';
  if (!route.model.trim()) return 'Model name is required.';
  if (!MODEL_PROVIDERS.includes(route.provider as ModelProvider)) return 'Invalid provider.';
  if (!MODEL_API_TYPES.includes(route.apiType as ModelApiType)) return 'Invalid API type.';
  if (!providerSupports(route.provider, route.apiType))
    return `${route.provider} does not support ${route.apiType}.`;
  let url: URL;
  try {
    url = new URL(route.baseUrl);
  } catch {
    return 'Base URL must be a valid HTTP URL.';
  }
  if (
    !['http:', 'https:'].includes(url.protocol) ||
    !url.hostname ||
    url.username ||
    url.password ||
    url.search ||
    url.hash
  )
    return 'Base URL must be an HTTP API prefix without credentials, query or fragment.';
  if (route.provider !== 'bedrock' && (!route.apiKey.trim() || isControl(route.apiKey)))
    return 'API key is required and must not contain control characters.';
  if (parseContextWindow(route.contextWindow) === null)
    return 'Context window must be an integer followed by k, m, b or t.';
  if (route.providerConfig !== null && !isObject(route.providerConfig))
    return 'provider_config must be a JSON object.';
  if (route.providerConfigJsonError) return route.providerConfigJsonError;
  const thinking = thinkingOptions(route);
  if (route.thinking && !thinking.includes(route.thinking))
    return `Thinking mode ${route.thinking} is not supported for this provider/API.`;
  const effort = effortOptions(route);
  if (route.reasoningEffort && !effort.includes(route.reasoningEffort))
    return `Reasoning effort ${route.reasoningEffort} is not supported for this provider/API.`;
  if (route.provider === 'deepseek' && route.apiType === 'chat_completions') {
    if (route.thinking === 'enabled' && !['high', 'max'].includes(route.reasoningEffort))
      return 'Enabled DeepSeek thinking requires reasoning effort high or max.';
    if (route.thinking !== 'enabled' && route.reasoningEffort)
      return 'DeepSeek reasoning effort is only available with enabled thinking.';
  }
  return null;
}
