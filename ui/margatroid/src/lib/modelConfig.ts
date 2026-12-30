import { t } from '@/i18n';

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
  /** Optional string fields explicitly present as empty strings in the source. */
  emptyFields?: string[];
  /** Editor-only stable rendering key; never serialized. */
  editorKey?: string;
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

function parseKey(raw: string): string {
  const key = raw.trim();
  if (key.startsWith('"') && key.endsWith('"')) {
    try {
      return JSON.parse(key) as string;
    } catch {
      return key.slice(1, -1);
    }
  }
  if (key.startsWith("'") && key.endsWith("'")) return key.slice(1, -1);
  return key;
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
      object[parseKey(entry.slice(0, equals))] = parseTomlValue(entry.slice(equals + 1));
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

function protectMultilineStrings(content: string): {
  content: string;
  restore: (value: unknown) => unknown;
} {
  const values: string[] = [];
  let output = '';
  let index = 0;
  while (index < content.length) {
    const char = content[index]!;
    if (char === '#') {
      const end = content.indexOf('\n', index);
      if (end < 0) {
        output += content.slice(index);
        break;
      }
      output += content.slice(index, end + 1);
      index = end + 1;
      continue;
    }
    if (content.startsWith('"""', index) || content.startsWith("'''", index)) {
      const quote = content.slice(index, index + 3);
      let cursor = index + 3;
      while (cursor < content.length) {
        if (quote === '"""' && content[cursor] === '\\') {
          cursor += 2;
          continue;
        }
        if (content.startsWith(quote, cursor)) break;
        cursor += 1;
      }
      let body = content.slice(index + 3, cursor);
      if (body.startsWith('\r\n')) body = body.slice(2);
      else if (body.startsWith('\n')) body = body.slice(1);
      if (quote === '"""') body = body.replace(/\\\r?\n[ \t]*/gu, '');
      const marker = `\uE000MF${values.length}\uE000`;
      values.push(body);
      output += JSON.stringify(marker);
      index = cursor < content.length ? cursor + 3 : content.length;
      continue;
    }
    if (char === '"' || char === "'") {
      let cursor = index + 1;
      while (cursor < content.length) {
        const current = content[cursor]!;
        if (char === '"' && current === '\\') {
          cursor += 2;
          continue;
        }
        if (current === char) {
          cursor += 1;
          break;
        }
        cursor += 1;
      }
      output += content.slice(index, cursor);
      index = cursor;
      continue;
    }
    output += char;
    index += 1;
  }
  const restore = (value: unknown): unknown => {
    if (typeof value === 'string') {
      const match = /^\uE000MF(\d+)\uE000$/u.exec(value);
      return match ? values[Number(match[1])] : value;
    }
    if (Array.isArray(value)) return value.map(restore);
    if (isObject(value)) {
      const result: Record<string, unknown> = {};
      for (const [key, item] of Object.entries(value)) result[key] = restore(item);
      return result;
    }
    return value;
  };
  return { content: output, restore };
}

function parseDocument(content: string): Record<string, unknown> {
  const protectedDocument = protectMultilineStrings(content);
  const root: Record<string, unknown> = {};
  let table = root;
  let model: Record<string, unknown> | null = null;
  const lines = protectedDocument.content.split(/\r?\n/u);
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
    assign(
      table,
      parseKey(statement.slice(0, equals)),
      parseTomlValue(statement.slice(equals + 1)),
    );
  }
  return protectedDocument.restore(root) as Record<string, unknown>;
}

function routeFromObject(value: Record<string, unknown>): ModelRoute {
  const providerConfig = isObject(value.provider_config) ? value.provider_config : null;
  const extra: Record<string, unknown> = {};
  for (const [key, item] of Object.entries(value)) {
    if (!KNOWN_ROUTE_FIELDS.has(key)) extra[key] = item;
  }
  const emptyFields = ['api_key', 'context_window', 'thinking', 'reasoning_effort'].filter(
    (key) => value[key] === '',
  );
  return {
    id: typeof value.id === 'string' ? value.id : '',
    model: typeof value.model === 'string' ? value.model : '',
    provider: typeof value.provider === 'string' ? value.provider : 'openai',
    apiType: typeof value.api_type === 'string' ? value.api_type : 'chat_completions',
    baseUrl: typeof value.base_url === 'string' ? value.base_url : '',
    apiKey: typeof value.api_key === 'string' ? value.api_key : '',
    contextWindow: typeof value.context_window === 'string' ? value.context_window : '',
    thinking: typeof value.thinking === 'string' ? value.thinking : '',
    reasoningEffort: typeof value.reasoning_effort === 'string' ? value.reasoning_effort : '',
    providerConfig,
    providerConfigText: providerConfig ? JSON.stringify(providerConfig, null, 2) : '',
    extra,
    ...(emptyFields.length ? { emptyFields } : {}),
  };
}

const documentExtras = new WeakMap<ModelRoute[], Record<string, unknown>>();

export function parseModelConfig(content: string | null): ModelRoute[] {
  if (!content) {
    const empty: ModelRoute[] = [];
    documentExtras.set(empty, {});
    return empty;
  }
  const root = parseDocument(content);
  const models = Array.isArray(root.models) ? root.models : [];
  const routes = models.filter(isObject).map(routeFromObject);
  const extras: Record<string, unknown> = {};
  for (const [key, value] of Object.entries(root)) {
    if (key !== 'models') extras[key] = value;
  }
  documentExtras.set(routes, extras);
  return routes;
}

export function parseModelRoutes(content: string | null): ModelRouteOption[] {
  return parseModelConfig(content)
    .filter((route) => route.id)
    .map((route) => ({ id: route.id, model: route.model || null }));
}

function formatKey(key: string): string {
  return /^[A-Za-z0-9_-]+$/u.test(key) ? key : JSON.stringify(key);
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
        return rendered === null ? '' : `${formatKey(key)} = ${rendered}`;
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
      if (rendered !== null) scalars.push(`${formatKey(key)} = ${rendered}`);
    }
  }
  if (scalars.length) lines.push(`[${path}]`, ...scalars, '');
  for (const [key, value] of tables) emitTable(value, `${path}.${formatKey(key)}`, lines);
}

function emitRootExtras(extras: Record<string, unknown>): string[] {
  const lines: string[] = [];
  const scalars: string[] = [];
  for (const [key, value] of Object.entries(extras)) {
    if (isObject(value)) continue;
    const rendered = formatValue(value);
    if (rendered !== null) scalars.push(`${formatKey(key)} = ${rendered}`);
  }
  if (scalars.length) lines.push(...scalars, '');
  for (const [key, value] of Object.entries(extras)) {
    if (isObject(value)) emitTable(value, formatKey(key), lines);
  }
  return lines;
}

export function serializeModelConfig(routes: ModelRoute[]): string {
  const extras = documentExtras.get(routes) ?? {};
  const extraLines = emitRootExtras(extras);
  if (!routes.length) {
    if (!extraLines.length) return 'models = []\n';
    return `${['models = []', ...extraLines].join('\n').trim()}\n`;
  }
  const lines: string[] = [...extraLines];
  for (const route of routes) {
    lines.push('[[models]]');
    const fields: [string, unknown][] = [
      ['id', route.id],
      ['model', route.model],
      ['provider', route.provider],
      ['api_type', route.apiType],
      ['base_url', route.baseUrl],
      [
        'api_key',
        route.apiKey || (route.emptyFields?.includes('api_key') ? '' : undefined),
      ],
      [
        'context_window',
        route.contextWindow ||
          (route.emptyFields?.includes('context_window') ? '' : undefined),
      ],
      ['thinking', route.thinking || (route.emptyFields?.includes('thinking') ? '' : undefined)],
      [
        'reasoning_effort',
        route.reasoningEffort ||
          (route.emptyFields?.includes('reasoning_effort') ? '' : undefined),
      ],
    ];
    for (const [key, value] of fields) {
      const rendered = formatValue(value);
      if (rendered !== null) lines.push(`${key} = ${rendered}`);
    }
    for (const [key, value] of Object.entries(route.extra)) {
      const rendered = formatValue(value);
      if (rendered !== null) lines.push(`${formatKey(key)} = ${rendered}`);
    }
    lines.push('');
    if (route.providerConfig !== null) {
      if (Object.keys(route.providerConfig).length)
        emitTable(route.providerConfig, 'models.provider_config', lines);
      else lines.push('[models.provider_config]', '');
    }
  }
  return `${lines.join('\n').trim()}\n`;
}

function isControl(value: string): boolean {
  return [...value].some((char) => {
    const code = char.codePointAt(0) ?? 0;
    return code <= 0x1f || (code >= 0x7f && code <= 0x9f);
  });
}

function parseContextWindow(value: string): bigint | null {
  const match = /^([1-9]\d*)([kmbt])$/iu.exec(value.trim());
  if (!match) return null;
  const multiplier = {
    k: 1_000n,
    m: 1_000_000n,
    b: 1_000_000_000n,
    t: 1_000_000_000_000n,
  }[match[2]!.toLowerCase() as 'k' | 'm' | 'b' | 't'];
  const parsed = BigInt(match[1]!);
  const total = parsed * multiplier;
  return total > 0n && total <= 9_223_372_036_854_775_807n ? total : null;
}

export function thinkingOptions(route: ModelRoute): string[] {
  if (route.provider === 'openai') return ['', 'enabled', 'disabled'];
  if (route.provider === 'openrouter' && route.apiType === 'chat_completions')
    return ['', 'enabled', 'disabled'];
  if (route.provider === 'anthropic') return ['', 'enabled', 'disabled', 'adaptive'];
  if (route.provider === 'deepseek' && route.apiType === 'chat_completions')
    return ['', 'enabled', 'disabled'];
  if (route.provider === 'azure' || route.provider === 'codex')
    return ['', 'enabled', 'disabled'];
  if (route.provider === 'mistral')
    return ['', 'enabled', 'reasoning', 'disabled', 'off'];
  return [''];
}

export function effortOptions(route: ModelRoute): string[] {
  if (route.provider === 'openai')
    return ['', 'none', 'minimal', 'low', 'medium', 'high', 'xhigh'];
  if (route.provider === 'openrouter' && route.apiType === 'chat_completions')
    return ['', 'none', 'minimal', 'low', 'medium', 'high', 'xhigh'];
  if (route.provider === 'azure' || route.provider === 'codex')
    return ['', 'none', 'minimal', 'low', 'medium', 'high', 'xhigh', 'max'];
  if (route.provider === 'anthropic') return ['', 'low', 'medium', 'high', 'max'];
  if (route.provider === 'deepseek' && route.apiType === 'chat_completions')
    return ['', 'high', 'max'];
  if (route.provider === 'mistral') return ['', 'none', 'low', 'medium', 'high', 'max'];
  if (route.provider === 'pi') return ['', 'minimal', 'low', 'medium', 'high', 'xhigh', 'max'];
  return [''];
}

function unknownKey(value: Record<string, unknown>, allowed: readonly string[]): string | null {
  return Object.keys(value).find((key) => !allowed.includes(key)) ?? null;
}
function nonEmptyText(value: unknown, maxBytes = 256): boolean {
  return (
    typeof value === 'string' &&
    value.trim().length > 0 &&
    !isControl(value) &&
    new TextEncoder().encode(value).length <= maxBytes
  );
}
function asciiToken(value: unknown): boolean {
  return (
    typeof value === 'string' &&
    /^[A-Za-z0-9_.-]+$/u.test(value) &&
    value.length > 0 &&
    !value.includes('..')
  );
}
function boolValue(value: unknown): boolean {
  return typeof value === 'boolean';
}
function toolChoiceError(value: unknown, allowAny: boolean): string | null {
  if (typeof value === 'string')
    return (allowAny
      ? ['auto', 'none', 'any', 'required']
      : ['auto', 'none', 'required']
    ).includes(value)
      ? null
      : t('tool_choice has an invalid value.');
  if (!isObject(value)) return t('tool_choice must be a string or function object.');
  const extra = unknownKey(value, ['type', 'function']);
  if (extra) return t('tool_choice.{extra} is not supported.', { extra });
  if (value.type !== 'function') return t('tool_choice.type must be function.');
  if (!isObject(value.function))
    return t('tool_choice.function must be an object.');
  const fnExtra = unknownKey(value.function, ['name']);
  if (fnExtra) return t('tool_choice.function.{fnExtra} is not supported.', { fnExtra });
  return nonEmptyText(value.function.name)
    ? null
    : t('tool_choice.function.name is required.');
}

const GOOGLE_CAPABILITIES = [
  'images',
  'function_call_ids',
  'multimodal_function_response',
  'require_thought_signatures',
  'thinking_budget',
  'thinking_level',
  'strict_tools',
] as const;

function googleConfigError(value: unknown, prefix: string): string | null {
  if (value === null || value === undefined) return null;
  if (!isObject(value)) return t('{prefix} must be an object.', { prefix });
  const extra = unknownKey(value, ['capabilities', 'thinking', 'tool_choice', 'cached_content']);
  if (extra) return t('{prefix}.{extra} is not supported.', { prefix, extra });
  let thinkingBudget = false;
  let thinkingLevel = false;
  let strictTools = false;
  if ('capabilities' in value) {
    if (!isObject(value.capabilities))
      return t('{prefix}.capabilities must be an object.', { prefix });
    const capExtra = unknownKey(value.capabilities, GOOGLE_CAPABILITIES);
    if (capExtra) return t('{prefix}.capabilities.{capExtra} is not supported.', { prefix, capExtra });
    for (const field of GOOGLE_CAPABILITIES) {
      if (field in value.capabilities && !boolValue(value.capabilities[field]))
        return t('{prefix}.capabilities.{field} must be a boolean.', { prefix, field });
    }
    thinkingBudget = value.capabilities.thinking_budget === true;
    thinkingLevel = value.capabilities.thinking_level === true;
    strictTools = value.capabilities.strict_tools === true;
  }
  if ('thinking' in value) {
    if (!isObject(value.thinking))
      return t('{prefix}.thinking must be an object.', { prefix });
    const thinking = value.thinking;
    const tExtra = unknownKey(thinking, ['include_thoughts', 'budget_tokens', 'level']);
    if (tExtra) return t('{prefix}.thinking.{tExtra} is not supported.', { prefix, tExtra });
    if ('include_thoughts' in thinking && !boolValue(thinking.include_thoughts))
      return t('{prefix}.thinking.include_thoughts must be a boolean.', { prefix });
    if ('budget_tokens' in thinking) {
      if (!thinkingBudget)
        return t('{prefix}.thinking.budget_tokens requires capabilities.thinking_budget.', { prefix });
      if (
        typeof thinking.budget_tokens !== 'number' ||
        !Number.isInteger(thinking.budget_tokens) ||
        thinking.budget_tokens < -1 ||
        thinking.budget_tokens > 2_147_483_647
      )
        return t('{prefix}.thinking.budget_tokens is out of range.', { prefix });
    }
    if ('level' in thinking) {
      if (!thinkingLevel)
        return t('{prefix}.thinking.level requires capabilities.thinking_level.', { prefix });
      if (!['MINIMAL', 'LOW', 'MEDIUM', 'HIGH', 'XHIGH'].includes(String(thinking.level)))
        return t('{prefix}.thinking.level has an invalid value.', { prefix });
    }
    if ('budget_tokens' in thinking && 'level' in thinking)
      return t('{prefix}.thinking must choose budget_tokens or level, not both.', { prefix });
  }
  if ('tool_choice' in value) {
    if (!['AUTO', 'NONE', 'ANY', 'VALIDATED'].includes(String(value.tool_choice)))
      return t('{prefix}.tool_choice has an invalid value.', { prefix });
    if (value.tool_choice === 'VALIDATED' && !strictTools)
      return t('{prefix}.tool_choice VALIDATED requires capabilities.strict_tools.', { prefix });
  }
  if (
    'cached_content' in value &&
    !(typeof value.cached_content === 'string' && value.cached_content.trim().length > 0 && !isControl(value.cached_content))
  )
    return t('{prefix}.cached_content must be a non-empty string.', { prefix });
  return null;
}

function bedrockAuthError(value: unknown, prefix: string): string | null {
  if (!isObject(value)) return t('{prefix} must be an object.', { prefix });
  if (value.type === 'bearer') {
    const extra = unknownKey(value, ['type', 'token']);
    if (extra) return t('{prefix}.{extra} is not supported.', { prefix, extra });
    if (!nonEmptyText(value.token)) return t('{prefix}.token is required.', { prefix });
    return null;
  }
  if (value.type === 'sig_v4') {
    const extra = unknownKey(value, [
      'type',
      'access_key_id',
      'secret_access_key',
      'session_token',
    ]);
    if (extra) return t('{prefix}.{extra} is not supported.', { prefix, extra });
    if (!nonEmptyText(value.access_key_id))
      return t('{prefix}.access_key_id is required.', { prefix });
    if (!nonEmptyText(value.secret_access_key))
      return t('{prefix}.secret_access_key is required.', { prefix });
    if ('session_token' in value && !nonEmptyText(value.session_token))
      return t('{prefix}.session_token must be a non-empty string.', { prefix });
    return null;
  }
  return t('{prefix}.type must be bearer or sig_v4.', { prefix });
}

function providerConfigError(route: ModelRoute): string | null {
  const config = route.providerConfig;
  if (SIMPLE_PROVIDERS.has(route.provider)) {
    if (config !== null) return t('provider_config must be omitted for this provider.');
    return null;
  }
  if (route.provider === 'azure') {
    if (!isObject(config)) return t('Azure provider_config is required.');
    const extra = unknownKey(config, [
      'deployment',
      'api_version',
      'auth_mode',
      'endpoint_mode',
      'developer_role',
    ]);
    if (extra) return t('provider_config.{extra} is not supported.', { extra });
    if (!nonEmptyText(config.deployment)) return t('provider_config.deployment is required.');
    if (!nonEmptyText(config.api_version)) return t('provider_config.api_version is required.');
    if (!['api_key', 'bearer_token'].includes(String(config.auth_mode)))
      return t('provider_config.auth_mode must be api_key or bearer_token.');
    if ('endpoint_mode' in config && config.endpoint_mode !== 'v1')
      return t('provider_config.endpoint_mode must be v1.');
    if ('developer_role' in config && !boolValue(config.developer_role))
      return t('provider_config.developer_role must be a boolean.');
    return null;
  }
  if (route.provider === 'codex') {
    if (!isObject(config)) return t('Codex provider_config is required.');
    const extra = unknownKey(config, [
      'account_id',
      'transport',
      'supports_max_output_tokens',
      'service_tier',
      'developer_role',
    ]);
    if (extra) return t('provider_config.{extra} is not supported.', { extra });
    if (
      !nonEmptyText(config.account_id) ||
      !/^[\x20-\x7e]+$/u.test(String(config.account_id))
    )
      return t('provider_config.account_id is required.');
    if ('transport' in config && config.transport !== 'sse')
      return t('provider_config.transport must be sse.');
    if ('supports_max_output_tokens' in config && !boolValue(config.supports_max_output_tokens))
      return t('provider_config.supports_max_output_tokens must be a boolean.');
    if (
      'service_tier' in config &&
      !['auto', 'default', 'flex', 'scale', 'priority', 'fast', 'ultrafast'].includes(
        String(config.service_tier),
      )
    )
      return t('provider_config.service_tier has an invalid value.');
    if ('developer_role' in config && !boolValue(config.developer_role))
      return t('provider_config.developer_role must be a boolean.');
    return null;
  }
  if (route.provider === 'google') return googleConfigError(config, 'provider_config');
  if (route.provider === 'vertex') {
    if (config !== null && !isObject(config))
      return t('provider_config must be an object.');
    const c = config ?? {};
    const extra = unknownKey(c, [
      'auth',
      'endpoint_scope',
      'project',
      'location',
      'publisher',
      'google',
    ]);
    if (extra) return t('provider_config.{extra} is not supported.', { extra });
    const auth = 'auth' in c ? c.auth : 'api_key';
    if (!['api_key', 'access_token'].includes(String(auth)))
      return t('provider_config.auth must be api_key or access_token.');
    const scope = 'endpoint_scope' in c ? c.endpoint_scope : 'project';
    if (!['project', 'collection'].includes(String(scope)))
      return t('provider_config.endpoint_scope must be project or collection.');
    if (scope === 'project') {
      if (!asciiToken(c.project)) return t('provider_config.project is required.');
      if (!asciiToken(c.location)) return t('provider_config.location is required.');
    } else {
      if ('project' in c || 'location' in c)
        return t('provider_config.project and location must be omitted for collection scope.');
    }
    if ('publisher' in c && !asciiToken(c.publisher))
      return t('provider_config.publisher must be a resource identifier.');
    if ('google' in c) {
      const issue = googleConfigError(c.google, 'provider_config.google');
      if (issue) return issue;
    }
    return null;
  }
  if (route.provider === 'bedrock') {
    if (!isObject(config)) return t('Bedrock provider_config is required.');
    const extra = unknownKey(config, ['region', 'auth', 'cache']);
    if (extra) return t('provider_config.{extra} is not supported.', { extra });
    if (typeof config.region !== 'string' || !/^[a-z0-9-]{1,64}$/u.test(config.region))
      return t('provider_config.region must be 1-64 lowercase letters, digits or hyphens.');
    const authIssue = bedrockAuthError(config.auth, 'provider_config.auth');
    if (authIssue) return authIssue;
    if ('cache' in config) {
      if (!isObject(config.cache)) return t('provider_config.cache must be an object.');
      const cacheExtra = unknownKey(config.cache, ['system', 'tools', 'last_user', 'ttl']);
      if (cacheExtra) return t('provider_config.cache.{cacheExtra} is not supported.', { cacheExtra });
      for (const key of ['system', 'tools', 'last_user'])
        if (key in config.cache && !boolValue(config.cache[key]))
          return t('provider_config.cache.{key} must be a boolean.', { key });
      if ('ttl' in config.cache && !['default', '1h'].includes(String(config.cache.ttl)))
        return t('provider_config.cache.ttl must be default or 1h.');
    }
    return null;
  }
  if (route.provider === 'mistral') {
    if (config === null) return null;
    if (!isObject(config)) return t('provider_config must be an object.');
    const extra = unknownKey(config, [
      'prompt_mode',
      'reasoning_effort',
      'cache_retention',
      'tool_choice',
    ]);
    if (extra) return t('provider_config.{extra} is not supported.', { extra });
    if ('prompt_mode' in config && config.prompt_mode !== 'reasoning')
      return t('provider_config.prompt_mode must be reasoning.');
    if (
      'reasoning_effort' in config &&
      !['none', 'low', 'medium', 'high', 'max'].includes(String(config.reasoning_effort))
    )
      return t('provider_config.reasoning_effort has an invalid value.');
    if (
      'cache_retention' in config &&
      !['none', 'short', 'long'].includes(String(config.cache_retention))
    )
      return t('provider_config.cache_retention has an invalid value.');
    if ('tool_choice' in config) {
      const issue = toolChoiceError(config.tool_choice, true);
      if (issue) return issue;
    }
    return null;
  }
  if (route.provider === 'pi') {
    if (config === null) return null;
    if (!isObject(config)) return t('provider_config must be an object.');
    const extra = unknownKey(config, [
      'reasoning',
      'cache_retention',
      'tool_choice',
      'debug',
    ]);
    if (extra) return t('provider_config.{extra} is not supported.', { extra });
    if (
      'reasoning' in config &&
      !['minimal', 'low', 'medium', 'high', 'xhigh', 'max'].includes(String(config.reasoning))
    )
      return t('provider_config.reasoning has an invalid value.');
    if (
      'cache_retention' in config &&
      !['none', 'short', 'long'].includes(String(config.cache_retention))
    )
      return t('provider_config.cache_retention has an invalid value.');
    if ('tool_choice' in config) {
      const issue = toolChoiceError(config.tool_choice, false);
      if (issue) return issue;
    }
    if ('debug' in config && !boolValue(config.debug))
      return t('provider_config.debug must be a boolean.');
    return null;
  }
  return t('Invalid provider.');
}

export function validateModelRoute(route: ModelRoute): string | null {
  if (
    !route.id.trim() ||
    new TextEncoder().encode(route.id).length > 256 ||
    isControl(route.id)
  )
    return t('Route id must be 1–256 bytes and contain no control characters.');
  if (!route.model.trim()) return t('Model name is required.');
  if (!MODEL_PROVIDERS.includes(route.provider as ModelProvider)) return t('Invalid provider.');
  if (!MODEL_API_TYPES.includes(route.apiType as ModelApiType)) return t('Invalid API type.');
  if (!providerSupports(route.provider, route.apiType))
    return t('{provider} does not support {apiType}.', { provider: route.provider, apiType: route.apiType });
  let url: URL;
  try {
    url = new URL(route.baseUrl);
  } catch {
    return t('Base URL must be a valid HTTP URL.');
  }
  if (
    !['http:', 'https:'].includes(url.protocol) ||
    !url.hostname ||
    url.username ||
    url.password ||
    url.search ||
    url.hash
  )
    return t('Base URL must be an HTTP API prefix without credentials, query or fragment.');
  if (route.provider === 'bedrock') {
    if (route.apiKey !== '')
      return t('Bedrock uses provider_config.auth credentials instead of api_key.');
  } else if (!route.apiKey.trim() || isControl(route.apiKey)) {
    return t('API key is required and must not contain control characters.');
  }
  if (
    (route.contextWindow.trim() || route.emptyFields?.includes('context_window')) &&
    parseContextWindow(route.contextWindow) === null
  )
    return t('Context window must be an integer followed by k, m, b or t.');
  if (route.providerConfig !== null && !isObject(route.providerConfig))
    return t('provider_config must be a JSON object.');
  if (route.providerConfigJsonError) return route.providerConfigJsonError;
  const configIssue = providerConfigError(route);
  if (configIssue) return configIssue;

  const thinking = thinkingOptions(route);
  if (route.thinking && !thinking.includes(route.thinking))
    return t('Thinking mode {thinking} is not supported for this provider/API.', { thinking: route.thinking });
  const effort = effortOptions(route);
  if (route.reasoningEffort && !effort.includes(route.reasoningEffort))
    return t('Reasoning effort {reasoningEffort} is not supported for this provider/API.', { reasoningEffort: route.reasoningEffort });
  if (route.provider === 'anthropic' && route.reasoningEffort && route.thinking !== 'adaptive')
    return t('Anthropic reasoning effort is available only with adaptive thinking.');
  if (
    ['openai', 'azure', 'codex'].includes(route.provider) ||
    (route.provider === 'openrouter' && route.apiType === 'chat_completions')
  ) {
    if (
      route.thinking === 'disabled' &&
      route.reasoningEffort &&
      route.reasoningEffort !== 'none'
    )
      return t('Disabled thinking conflicts with a non-none reasoning effort.');
  }
  if (route.provider === 'deepseek' && route.apiType === 'chat_completions') {
    if (route.thinking === 'enabled' && !['high', 'max'].includes(route.reasoningEffort))
      return t('Enabled DeepSeek thinking requires reasoning effort high or max.');
    if (route.thinking !== 'enabled' && route.reasoningEffort)
      return t('DeepSeek reasoning effort is only available with enabled thinking.');
  }
  const nested = route.providerConfig;
  if (route.provider === 'mistral' && isObject(nested)) {
    if (
      ['enabled', 'reasoning'].includes(route.thinking) &&
      'prompt_mode' in nested
    )
      return t('Choose either top-level thinking or provider_config.prompt_mode.');
    if (route.reasoningEffort && 'reasoning_effort' in nested)
      return t('Choose either top-level reasoning_effort or provider_config.reasoning_effort.');
  }
  if (route.provider === 'pi' && isObject(nested)) {
    if (route.thinking)
      return t('Pi uses provider_config thinking settings instead of top-level thinking.');
    if (route.reasoningEffort && 'reasoning' in nested)
      return t('Choose either top-level reasoning_effort or provider_config.reasoning.');
  }
  return null;
}
