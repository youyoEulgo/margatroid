<script setup lang="ts">
import { t } from '@/i18n';
import { computed, ref, toRaw, watch } from 'vue';
import { storeToRefs } from 'pinia';
import { Plus, Trash2 } from 'lucide-vue-next';
import ConfirmDialog from '@/components/ConfirmDialog.vue';
import FormSelect from '@/components/FormSelect.vue';
import { confirmCurrent, useConfirm } from '@/lib/confirm';
import { useWorkbenchStore } from '@/stores/workbench';
import {
  MODEL_PROVIDERS,
  parseModelConfig,
  serializeModelConfig,
  providerNeedsConfig,
  supportedApiTypes,
  thinkingOptions,
  effortOptions,
  validateModelRoute,
  type ModelRoute,
} from '@/lib/modelConfig';

const store = useWorkbenchStore();
const { modelConfigContent, modelConfigError, modelConfigLoading } = storeToRefs(store);
const {
  request: confirmRequest,
  ask: askConfirm,
  accept: confirmAccept,
  dismiss: confirmDismiss,
} = useConfirm();
const routes = ref<ModelRoute[]>([]);
const mode = ref<'form' | 'raw'>('form');
const rawDraft = ref('');
const initialized = ref(false);
const dirty = ref(false);
const saving = ref(false);
const notice = ref<(() => string) | null>(null);
const externalChange = ref(false);
const rowError = ref<number | null>(null);
let draftRevision = 0;
let baseContent: string | null = null;
let editorKeyCounter = 0;

function withEditorKeys(routes: ModelRoute[]): ModelRoute[] {
  for (const route of routes) {
    if (!route.editorKey) route.editorKey = `route-${++editorKeyCounter}`;
  }
  return routes;
}

function isObject(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

function blankRoute(): ModelRoute {
  return {
    id: '',
    model: '',
    provider: 'openai',
    apiType: 'chat_completions',
    baseUrl: '',
    apiKey: '',
    contextWindow: '',
    thinking: '',
    reasoningEffort: '',
    providerConfig: null,
    providerConfigText: '',
    extra: {},
    providerConfigJsonError: null,
    editorKey: `route-${++editorKeyCounter}`,
  };
}

const canSave = computed(
  () => initialized.value && dirty.value && !saving.value && !modelConfigLoading.value,
);

function syncProviderConfigText(route: ModelRoute) {
  route.providerConfigText = route.providerConfig
    ? JSON.stringify(route.providerConfig, null, 2)
    : '';
  route.providerConfigJsonError = null;
}

function providerConfigTextChanged(route: ModelRoute) {
  route.providerConfigJsonError = null;
  const text = route.providerConfigText.trim();
  if (!text) {
    route.providerConfig = null;
    markDirty();
    return;
  }
  try {
    const parsed: unknown = JSON.parse(text);
    if (!isObject(parsed)) {
      route.providerConfigJsonError = 'provider_config must be a JSON object.';
    } else {
      route.providerConfig = parsed;
    }
  } catch {
    route.providerConfigJsonError = 'provider_config must be valid JSON.';
  }
  markDirty();
}

function defaultProviderConfig(provider: string): Record<string, unknown> | null {
  switch (provider) {
    case 'azure':
      return {
        deployment: '',
        api_version: 'v1',
        auth_mode: 'api_key',
        endpoint_mode: 'v1',
        developer_role: false,
      };
    case 'codex':
      return {
        account_id: '',
        transport: 'sse',
        supports_max_output_tokens: true,
        developer_role: true,
      };
    case 'vertex':
      return {
        auth: 'api_key',
        endpoint_scope: 'project',
        project: '',
        location: '',
        publisher: 'google',
      };
    case 'bedrock':
      return {
        region: '',
        auth: { type: 'bearer', token: '' },
        cache: { ttl: 'default' },
      };
    case 'google':
    case 'mistral':
    case 'pi':
      return {};
    default:
      return null;
  }
}

watch(
  modelConfigContent,
  (content) => {
    if (content === null) return;
    if (!initialized.value) {
      routes.value = withEditorKeys(parseModelConfig(content));
      rawDraft.value = content;
      baseContent = content;
      initialized.value = true;
      return;
    }
    if (!dirty.value) {
      routes.value = withEditorKeys(parseModelConfig(content));
      rawDraft.value = content;
      baseContent = content;
      externalChange.value = false;
    } else if (content !== baseContent) {
      externalChange.value = true;
    }
  },
  { immediate: true },
);

function markDirty() {
  dirty.value = true;
  draftRevision += 1;
  notice.value = null;
  rowError.value = null;
}

function addRoute() {
  routes.value.push(blankRoute());
  markDirty();
}

function removeRoute(index: number) {
  routes.value.splice(index, 1);
  if (rowError.value === index) rowError.value = null;
  else if (rowError.value !== null && rowError.value > index) rowError.value -= 1;
  markDirty();
}

function clearUnsupportedAdvanced(route: ModelRoute) {
  if (!thinkingOptions(route).includes(route.thinking)) route.thinking = '';
  if (!effortOptions(route).includes(route.reasoningEffort)) route.reasoningEffort = '';
}

function providerChanged(route: ModelRoute) {
  const supported = supportedApiTypes(route.provider);
  if (!supported.includes(route.apiType)) route.apiType = supported[0] ?? 'chat_completions';
  route.providerConfig = defaultProviderConfig(route.provider);
  syncProviderConfigText(route);
  clearUnsupportedAdvanced(route);
  markDirty();
}

function apiTypeChanged(route: ModelRoute) {
  clearUnsupportedAdvanced(route);
  markDirty();
}

function thinkingChanged(route: ModelRoute) {
  if (!thinkingOptions(route).includes(route.thinking)) route.thinking = '';
  if (!effortOptions(route).includes(route.reasoningEffort)) route.reasoningEffort = '';
  if (
    ['openai', 'azure', 'codex'].includes(route.provider) &&
    route.thinking === 'enabled' &&
    !route.reasoningEffort
  )
    route.reasoningEffort = 'medium';
  if (route.provider === 'anthropic' && route.thinking !== 'adaptive')
    route.reasoningEffort = '';
  if (route.provider === 'deepseek' && route.apiType === 'chat_completions') {
    if (route.thinking !== 'enabled') route.reasoningEffort = '';
    else if (!route.reasoningEffort) route.reasoningEffort = 'high';
  }
  markDirty();
}

function displayOptions(values: readonly string[]) {
  return values.map((value) => {
    if (value === '') {
      // Service tier also offers an explicit "default" value.
      return { value, label: values.includes('default') ? t('Use provider default') : t('Default') };
    }
    // Preserve the exact provider option that is written to TOML.
    return { value, label: value };
  });
}

function apiKeyLabel(route: ModelRoute): string {
  if (route.provider === 'codex') return 'Access token';
  if (route.provider === 'azure' && configValue(route, 'auth_mode') === 'bearer_token')
    return 'Bearer token';
  if (route.provider === 'vertex' && configValue(route, 'auth') === 'access_token')
    return 'Access token';
  return 'API key';
}

function ensureProviderConfig(route: ModelRoute): Record<string, unknown> {
  if (!isObject(route.providerConfig)) route.providerConfig = {};
  return route.providerConfig;
}

function configValue(route: ModelRoute, path: string): unknown {
  let cursor: unknown = route.providerConfig;
  for (const part of path.split('.')) {
    if (!isObject(cursor)) return undefined;
    cursor = cursor[part];
  }
  return cursor;
}

function setConfigValue(route: ModelRoute, path: string, value: unknown) {
  const parts = path.split('.');
  if (value === undefined || value === null || value === '') {
    if (!isObject(route.providerConfig)) return;
    let cursor: Record<string, unknown> = route.providerConfig;
    for (let index = 0; index < parts.length - 1; index += 1) {
      const next = cursor[parts[index]!];
      if (!isObject(next)) return;
      cursor = next;
    }
    delete cursor[parts[parts.length - 1]!];
  } else {
    const config = ensureProviderConfig(route);
    let cursor: Record<string, unknown> = config;
    for (let index = 0; index < parts.length - 1; index += 1) {
      const key = parts[index]!;
      if (!isObject(cursor[key])) cursor[key] = {};
      cursor = cursor[key] as Record<string, unknown>;
    }
    cursor[parts[parts.length - 1]!] = value;
  }
  syncProviderConfigText(route);
  markDirty();
}

function configText(route: ModelRoute, path: string): string {
  const value = configValue(route, path);
  return value === undefined || value === null ? '' : String(value);
}

function setConfigBoolean(route: ModelRoute, path: string, value: boolean) {
  setConfigValue(route, path, value);
}

function setConfigNumber(route: ModelRoute, path: string, raw: string) {
  if (!raw.trim()) {
    setConfigValue(route, path, undefined);
    return;
  }
  const value = Number(raw);
  if (!Number.isFinite(value)) return;
  setConfigValue(route, path, value);
}

function setVertexScope(route: ModelRoute, scope: string) {
  setConfigValue(route, 'endpoint_scope', scope);
  if (scope === 'collection') {
    setConfigValue(route, 'project', undefined);
    setConfigValue(route, 'location', undefined);
  }
}

function setBedrockAuthType(route: ModelRoute, type: string) {
  const config = ensureProviderConfig(route);
  config.auth =
    type === 'sig_v4'
      ? { type: 'sig_v4', access_key_id: '', secret_access_key: '' }
      : { type: 'bearer', token: '' };
  syncProviderConfigText(route);
  markDirty();
}

function toolChoiceKind(route: ModelRoute, path: string): string {
  const value = configValue(route, path);
  if (typeof value === 'string') return value || 'default';
  if (isObject(value) && value.type === 'function') return 'function';
  return 'default';
}

function setToolChoice(route: ModelRoute, path: string, value: string) {
  if (value === 'default') {
    setConfigValue(route, path, undefined);
    return;
  }
  if (value === 'function') {
    setConfigValue(route, path, { type: 'function', function: { name: '' } });
    return;
  }
  setConfigValue(route, path, value);
}

function setToolChoiceName(route: ModelRoute, path: string, name: string) {
  const current = configValue(route, path);
  const base = isObject(current) ? current : { type: 'function', function: {} };
  const fn = isObject(base.function) ? base.function : {};
  setConfigValue(route, path, {
    type: 'function',
    function: { ...fn, ...(name ? { name } : {}) },
  });
}

function useServerVersion() {
  if (modelConfigContent.value !== null) {
    routes.value = withEditorKeys(parseModelConfig(modelConfigContent.value));
    rawDraft.value = modelConfigContent.value;
    baseContent = modelConfigContent.value;
  }
  dirty.value = false;
  externalChange.value = false;
  rowError.value = null;
  notice.value = null;
  draftRevision += 1;
}

async function reload() {
  if (
    dirty.value &&
    !(await confirmCurrent(
      askConfirm,
      { title: t('Discard unsaved model changes and reload?'), confirmLabel: t('Discard'), danger: true },
      () => [draftRevision, dirty.value, mode.value],
    ))
  )
    return;
  dirty.value = false;
  externalChange.value = false;
  rowError.value = null;
  notice.value = null;
  draftRevision += 1;
  if (modelConfigContent.value !== null) {
    routes.value = withEditorKeys(parseModelConfig(modelConfigContent.value));
    rawDraft.value = modelConfigContent.value;
    baseContent = modelConfigContent.value;
    initialized.value = true;
  }
  store.requestModelConfig();
}

function switchMode(next: 'form' | 'raw') {
  if (next === mode.value) return;
  if (next === 'raw') {
    if (routes.value.some((route) => route.providerConfigJsonError)) {
      notice.value = () => t('Fix invalid provider_config JSON before switching to TOML.');
      return;
    }
    rawDraft.value =
      dirty.value && mode.value === 'form'
        ? serializeModelConfig(toRaw(routes.value))
        : (baseContent ?? rawDraft.value);
    mode.value = 'raw';
    return;
  }
  routes.value = withEditorKeys(parseModelConfig(rawDraft.value));
  mode.value = 'form';
}

async function save() {
  if (!canSave.value) return;
  rowError.value = null;
  notice.value = null;
  let text = rawDraft.value;
  if (mode.value === 'form') {
    const ids = new Set<string>();
    for (const [index, route] of routes.value.entries()) {
      const error = validateModelRoute(route);
      if (error) {
        rowError.value = index;
        // Re-evaluate the localized error when the language changes.
        notice.value = () => validateModelRoute(route) ?? error;
        return;
      }
      if (ids.has(route.id)) {
        rowError.value = index;
        notice.value = () => t('Route id must be unique across the file.');
        return;
      }
      ids.add(route.id);
    }
    text = serializeModelConfig(toRaw(routes.value));
  }
  if (new TextEncoder().encode(text).length > 1048576) {
    notice.value = () => t('Model configuration exceeds the 1 MiB UTF-8 limit.');
    return;
  }
  const submittedRevision = draftRevision;
  saving.value = true;
  try {
    await store.updateModelConfig(text);
    if (draftRevision === submittedRevision) {
      dirty.value = false;
      externalChange.value = false;
      baseContent = modelConfigContent.value ?? text;
      notice.value = () => t('Model configuration saved.');
    } else {
      notice.value = () => t('Earlier revision saved; newer edits remain unsaved.');
    }
  } catch (error) {
    notice.value = () =>
      error instanceof Error ? error.message : t('Model configuration was not saved');
  } finally {
    saving.value = false;
  }
}
</script>

<template>
  <section class="model-config-panel">
    <div class="model-config-heading">
      <div>
        <strong>models.toml</strong>
        <span>{{ routes.length === 1 ? t('{count} route', { count: routes.length }) : t('{count} routes', { count: routes.length }) }}</span>
      </div>
      <div class="model-config-actions">
        <button type="button" class="secondary-button" @click="switchMode(mode === 'form' ? 'raw' : 'form')">
          {{ mode === 'form' ? t('Edit TOML') : t('Edit form') }}
        </button>
        <button type="button" class="secondary-button" :disabled="modelConfigLoading" @click="reload">
          {{ t('Reload') }}
        </button>
      </div>
    </div>
    <p v-if="externalChange" class="model-config-notice" role="status">
      {{ t('The model file changed outside this editor.') }}
      <button type="button" class="text-button" @click="useServerVersion">
        {{ t('Use server version') }}
      </button>
    </p>
    <p v-if="modelConfigError" class="form-error">
      {{
        initialized
          ? t('Model configuration sync failed: {error}', { error: modelConfigError })
          : t('Model configuration is unavailable: {error}', { error: modelConfigError })
      }}
    </p>

    <div v-if="mode === 'raw'" class="model-raw-editor">
      <p class="field-hint">
        {{ t('Raw TOML edit preserves comments and fields not shown by the quick form. Backend validation applies before the file is replaced.') }}
      </p>
      <textarea
        v-model="rawDraft"
        class="field-input schema-json model-raw-text"
        spellcheck="false"
        :aria-label="t('Model configuration TOML')"
        @input="markDirty"
      ></textarea>
    </div>

    <template v-else>
      <div v-if="routes.length" class="model-route-list">
        <article
          v-for="(route, index) in routes"
          :key="route.editorKey ?? index"
          :class="['model-route-card', { 'model-route-card--invalid': rowError === index }]"
        >
          <div class="model-route-heading">
            <strong>{{ t('Route {number}', { number: index + 1 }) }}</strong>
            <button
              type="button"
              class="model-route-remove"
              :title="t('Remove route')"
              :aria-label="t('Remove route')"
              @click="removeRoute(index)"
            >
              <Trash2 :size="14" />
            </button>
          </div>
          <div class="model-route-grid">
            <label>
              <span>{{ t('Route id') }}</span>
              <input v-model="route.id" class="field-input" @input="markDirty" />
            </label>
            <label>
              <span>{{ t('Model name') }}</span>
              <input v-model="route.model" class="field-input" @input="markDirty" />
            </label>
            <label>
              <span>Provider</span>
              <FormSelect
                v-model="route.provider"
                :options="MODEL_PROVIDERS"
                @change="providerChanged(route)"
              />
            </label>
            <label>
              <span>{{ t('API type') }}</span>
              <FormSelect
                v-model="route.apiType"
                :options="supportedApiTypes(route.provider)"
                @change="apiTypeChanged(route)"
              />
            </label>
            <label class="model-route-wide">
              <span>Base URL</span>
              <input
                v-model="route.baseUrl"
                class="field-input"
                placeholder="https://api.example.com/v1"
                @input="markDirty"
              />
            </label>
            <label v-if="route.provider !== 'bedrock'" class="model-route-wide">
              <span>{{ apiKeyLabel(route) }}</span>
              <input
                v-model="route.apiKey"
                class="field-input"
                type="password"
                autocomplete="off"
                @input="markDirty"
              />
            </label>
            <p v-else class="field-hint model-route-wide">
              {{ t('Bedrock credentials are configured in provider_config.auth.') }}
            </p>
            <label>
              <span>{{ t('Context window') }}</span>
              <input
                v-model="route.contextWindow"
                class="field-input"
                placeholder="1m"
                @input="markDirty"
              />
            </label>
            <label>
              <span>{{ t('Thinking mode') }}</span>
              <FormSelect
                v-model="route.thinking"
                :options="displayOptions(thinkingOptions(route))"
                :placeholder="t('default')"
                :disabled="thinkingOptions(route).length <= 1"
                @change="thinkingChanged(route)"
              />
            </label>
            <label>
              <span>{{ t('Reasoning effort') }}</span>
              <FormSelect
                v-model="route.reasoningEffort"
                :options="displayOptions(effortOptions(route))"
                :placeholder="t('default')"
                :disabled="effortOptions(route).length <= 1"
                @change="markDirty"
              />
            </label>

            <template v-if="route.provider === 'azure'">
              <label>
                <span>{{ t('Deployment') }}</span>
                <input
                  :value="configText(route, 'deployment')"
                  class="field-input"
                  @input="setConfigValue(route, 'deployment', ($event.target as HTMLInputElement).value)"
                />
              </label>
              <label>
                <span>{{ t('API version') }}</span>
                <input
                  :value="configText(route, 'api_version')"
                  class="field-input"
                  placeholder="v1"
                  @input="setConfigValue(route, 'api_version', ($event.target as HTMLInputElement).value)"
                />
              </label>
              <label>
                <span>{{ t('Auth mode') }}</span>
                <FormSelect
                  :model-value="configText(route, 'auth_mode')"
                  :options="displayOptions(['api_key', 'bearer_token'])"
                  @change="setConfigValue(route, 'auth_mode', $event)"
                />
              </label>
              <label>
                <span>{{ t('Endpoint mode') }}</span>
                <FormSelect
                  :model-value="configText(route, 'endpoint_mode')"
                  :options="['v1']"
                  @change="setConfigValue(route, 'endpoint_mode', $event)"
                />
              </label>
              <label class="model-check">
                <input
                  type="checkbox"
                  :checked="configValue(route, 'developer_role') === true"
                  @change="setConfigBoolean(route, 'developer_role', ($event.target as HTMLInputElement).checked)"
                />
                <span>{{ t('Developer role (system projection)') }}</span>
              </label>
            </template>

            <template v-if="route.provider === 'codex'">
              <label class="model-route-wide">
                <span>{{ t('Account ID') }}</span>
                <input
                  :value="configText(route, 'account_id')"
                  class="field-input"
                  @input="setConfigValue(route, 'account_id', ($event.target as HTMLInputElement).value)"
                />
              </label>
              <label>
                <span>{{ t('Transport') }}</span>
                <FormSelect
                  :model-value="configText(route, 'transport')"
                  :options="['sse']"
                  @change="setConfigValue(route, 'transport', $event)"
                />
              </label>
              <label>
                <span>{{ t('Service tier') }}</span>
                <FormSelect
                  :model-value="configText(route, 'service_tier')"
                  :options="displayOptions(['', 'auto', 'default', 'flex', 'scale', 'priority', 'fast', 'ultrafast'])"
                  :placeholder="t('default')"
                  @change="setConfigValue(route, 'service_tier', $event)"
                />
              </label>
              <label class="model-check">
                <input
                  type="checkbox"
                  :checked="configValue(route, 'supports_max_output_tokens') === true"
                  @change="setConfigBoolean(route, 'supports_max_output_tokens', ($event.target as HTMLInputElement).checked)"
                />
                <span>{{ t('Supports max_output_tokens') }}</span>
              </label>
              <label class="model-check">
                <input
                  type="checkbox"
                  :checked="configValue(route, 'developer_role') === true"
                  @change="setConfigBoolean(route, 'developer_role', ($event.target as HTMLInputElement).checked)"
                />
                <span>{{ t('Developer role') }}</span>
              </label>
            </template>

            <template v-if="route.provider === 'google' || route.provider === 'vertex'">
              <template v-if="route.provider === 'vertex'">
                <label>
                  <span>{{ t('Auth') }}</span>
                  <FormSelect
                    :model-value="configText(route, 'auth')"
                    :options="displayOptions(['api_key', 'access_token'])"
                    :placeholder="t('api_key')"
                    @change="setConfigValue(route, 'auth', $event)"
                  />
                </label>
                <label>
                  <span>{{ t('Endpoint scope') }}</span>
                  <FormSelect
                    :model-value="configText(route, 'endpoint_scope')"
                    :options="displayOptions(['project', 'collection'])"
                    :placeholder="t('project')"
                    @change="setVertexScope(route, $event)"
                  />
                </label>
                <label v-if="configText(route, 'endpoint_scope') !== 'collection'">
                  <span>{{ t('Project') }}</span>
                  <input
                    :value="configText(route, 'project')"
                    class="field-input"
                    @input="setConfigValue(route, 'project', ($event.target as HTMLInputElement).value)"
                  />
                </label>
                <label v-if="configText(route, 'endpoint_scope') !== 'collection'">
                  <span>{{ t('Location') }}</span>
                  <input
                    :value="configText(route, 'location')"
                    class="field-input"
                    placeholder="us-central1"
                    @input="setConfigValue(route, 'location', ($event.target as HTMLInputElement).value)"
                  />
                </label>
                <label>
                  <span>{{ t('Publisher') }}</span>
                  <input
                    :value="configText(route, 'publisher')"
                    class="field-input"
                    placeholder="google"
                    @input="setConfigValue(route, 'publisher', ($event.target as HTMLInputElement).value)"
                  />
                </label>
              </template>
              <label
                v-for="capability in [
                  'images',
                  'function_call_ids',
                  'multimodal_function_response',
                  'require_thought_signatures',
                  'thinking_budget',
                  'thinking_level',
                  'strict_tools',
                ]"
                :key="capability"
                class="model-check"
              >
                <input
                  type="checkbox"
                  :checked="configValue(route, (route.provider === 'vertex' ? 'google.capabilities.' : 'capabilities.') + capability) === true"
                  @change="
                    setConfigBoolean(
                      route,
                      (route.provider === 'vertex' ? 'google.capabilities.' : 'capabilities.') + capability,
                      ($event.target as HTMLInputElement).checked,
                    )
                  "
                />
                <span>{{ t(capability) }}</span>
              </label>
              <label class="model-check">
                <input
                  type="checkbox"
                  :checked="configValue(route, (route.provider === 'vertex' ? 'google.thinking.include_thoughts' : 'thinking.include_thoughts')) === true"
                  @change="
                    setConfigBoolean(
                      route,
                      route.provider === 'vertex'
                        ? 'google.thinking.include_thoughts'
                        : 'thinking.include_thoughts',
                      ($event.target as HTMLInputElement).checked,
                    )
                  "
                />
                <span>{{ t('Include thoughts') }}</span>
              </label>
              <label>
                <span>{{ t('Thinking budget tokens') }}</span>
                <input
                  class="field-input"
                  type="number"
                  :value="configText(route, route.provider === 'vertex' ? 'google.thinking.budget_tokens' : 'thinking.budget_tokens')"
                  placeholder="-1..2147483647"
                  @input="
                    setConfigNumber(
                      route,
                      route.provider === 'vertex'
                        ? 'google.thinking.budget_tokens'
                        : 'thinking.budget_tokens',
                      ($event.target as HTMLInputElement).value,
                    )
                  "
                />
              </label>
              <label>
                <span>{{ t('Thinking level') }}</span>
                <FormSelect
                  :model-value="configText(route, route.provider === 'vertex' ? 'google.thinking.level' : 'thinking.level')"
                  :options="displayOptions(['', 'MINIMAL', 'LOW', 'MEDIUM', 'HIGH', 'XHIGH'])"
                  :placeholder="t('not set')"
                  @change="
                    setConfigValue(
                      route,
                      route.provider === 'vertex'
                        ? 'google.thinking.level'
                        : 'thinking.level',
                      $event,
                    )
                  "
                />
              </label>
              <label>
                <span>{{ t('Tool choice') }}</span>
                <FormSelect
                  :model-value="configText(route, route.provider === 'vertex' ? 'google.tool_choice' : 'tool_choice')"
                  :options="displayOptions(['', 'AUTO', 'NONE', 'ANY', 'VALIDATED'])"
                  :placeholder="t('default')"
                  @change="
                    setConfigValue(
                      route,
                      route.provider === 'vertex' ? 'google.tool_choice' : 'tool_choice',
                      $event,
                    )
                  "
                />
              </label>
              <label class="model-route-wide">
                <span>{{ t('Cached content') }}</span>
                <input
                  :value="configText(route, route.provider === 'vertex' ? 'google.cached_content' : 'cached_content')"
                  class="field-input"
                  @input="
                    setConfigValue(
                      route,
                      route.provider === 'vertex' ? 'google.cached_content' : 'cached_content',
                      ($event.target as HTMLInputElement).value,
                    )
                  "
                />
              </label>
            </template>

            <template v-if="route.provider === 'bedrock'">
              <label>
                <span>{{ t('Region') }}</span>
                <input
                  :value="configText(route, 'region')"
                  class="field-input"
                  placeholder="us-east-1"
                  @input="setConfigValue(route, 'region', ($event.target as HTMLInputElement).value)"
                />
              </label>
              <label>
                <span>{{ t('Auth type') }}</span>
                <FormSelect
                  :model-value="configText(route, 'auth.type') || 'bearer'"
                  :options="displayOptions(['bearer', 'sig_v4'])"
                  @change="setBedrockAuthType(route, $event)"
                />
              </label>
              <label v-if="configText(route, 'auth.type') === 'sig_v4'">
                <span>{{ t('Access key id') }}</span>
                <input
                  :value="configText(route, 'auth.access_key_id')"
                  class="field-input"
                  @input="setConfigValue(route, 'auth.access_key_id', ($event.target as HTMLInputElement).value)"
                />
              </label>
              <label v-if="configText(route, 'auth.type') === 'sig_v4'">
                <span>{{ t('Secret access key') }}</span>
                <input
                  type="password"
                  :value="configText(route, 'auth.secret_access_key')"
                  class="field-input"
                  autocomplete="off"
                  @input="setConfigValue(route, 'auth.secret_access_key', ($event.target as HTMLInputElement).value)"
                />
              </label>
              <label v-if="configText(route, 'auth.type') === 'sig_v4'">
                <span>Session token</span>
                <input
                  type="password"
                  :value="configText(route, 'auth.session_token')"
                  class="field-input"
                  autocomplete="off"
                  @input="setConfigValue(route, 'auth.session_token', ($event.target as HTMLInputElement).value)"
                />
              </label>
              <label v-else class="model-route-wide">
                <span>Bearer token</span>
                <input
                  type="password"
                  :value="configText(route, 'auth.token')"
                  class="field-input"
                  autocomplete="off"
                  @input="setConfigValue(route, 'auth.token', ($event.target as HTMLInputElement).value)"
                />
              </label>
              <label class="model-check">
                <input
                  type="checkbox"
                  :checked="configValue(route, 'cache.system') === true"
                  @change="setConfigBoolean(route, 'cache.system', ($event.target as HTMLInputElement).checked)"
                />
                <span>{{ t('Cache system') }}</span>
              </label>
              <label class="model-check">
                <input
                  type="checkbox"
                  :checked="configValue(route, 'cache.tools') === true"
                  @change="setConfigBoolean(route, 'cache.tools', ($event.target as HTMLInputElement).checked)"
                />
                <span>{{ t('Cache tools') }}</span>
              </label>
              <label class="model-check">
                <input
                  type="checkbox"
                  :checked="configValue(route, 'cache.last_user') === true"
                  @change="setConfigBoolean(route, 'cache.last_user', ($event.target as HTMLInputElement).checked)"
                />
                <span>{{ t('Cache last user') }}</span>
              </label>
              <label>
                <span>{{ t('Cache TTL') }}</span>
                <FormSelect
                  :model-value="configText(route, 'cache.ttl') || 'default'"
                  :options="displayOptions(['default', '1h'])"
                  @change="setConfigValue(route, 'cache.ttl', $event === 'default' ? undefined : $event)"
                />
              </label>
            </template>

            <template v-if="route.provider === 'mistral' || route.provider === 'pi'">
              <label v-if="route.provider === 'mistral'">
                <span>{{ t('Prompt mode') }}</span>
                <FormSelect
                  :model-value="configText(route, 'prompt_mode')"
                  :options="displayOptions(['', 'reasoning'])"
                  :placeholder="t('default')"
                  @change="setConfigValue(route, 'prompt_mode', $event)"
                />
              </label>
              <label v-if="route.provider === 'mistral'">
                <span>{{ t('Nested reasoning effort') }}</span>
                <FormSelect
                  :model-value="configText(route, 'reasoning_effort')"
                  :options="displayOptions(['', 'none', 'low', 'medium', 'high', 'max'])"
                  :placeholder="t('default')"
                  @change="setConfigValue(route, 'reasoning_effort', $event)"
                />
              </label>
              <label v-else>
                <span>{{ t('Nested reasoning') }}</span>
                <FormSelect
                  :model-value="configText(route, 'reasoning')"
                  :options="displayOptions(['', 'minimal', 'low', 'medium', 'high', 'xhigh', 'max'])"
                  :placeholder="t('default')"
                  @change="setConfigValue(route, 'reasoning', $event)"
                />
              </label>
              <label>
                <span>{{ t('Cache retention') }}</span>
                <FormSelect
                  :model-value="configText(route, 'cache_retention')"
                  :options="displayOptions(['', 'none', 'short', 'long'])"
                  :placeholder="t('default')"
                  @change="setConfigValue(route, 'cache_retention', $event)"
                />
              </label>
              <label>
                <span>{{ t('Tool choice') }}</span>
                <FormSelect
                  :model-value="toolChoiceKind(route, 'tool_choice')"
                  :options="displayOptions(route.provider === 'mistral' ? ['default', 'auto', 'none', 'any', 'required', 'function'] : ['default', 'auto', 'none', 'required', 'function'])"
                  @change="setToolChoice(route, 'tool_choice', $event)"
                />
              </label>
              <label v-if="toolChoiceKind(route, 'tool_choice') === 'function'">
                <span>{{ t('Tool function name') }}</span>
                <input
                  :value="configText(route, 'tool_choice.function.name')"
                  class="field-input"
                  @input="setToolChoiceName(route, 'tool_choice', ($event.target as HTMLInputElement).value)"
                />
              </label>
              <label v-if="route.provider === 'pi'" class="model-check">
                <input
                  type="checkbox"
                  :checked="configValue(route, 'debug') === true"
                  @change="setConfigBoolean(route, 'debug', ($event.target as HTMLInputElement).checked)"
                />
                <span>{{ t('Debug') }}</span>
              </label>
            </template>

            <details
              v-if="providerNeedsConfig(route.provider) || route.providerConfigText"
              class="model-route-wide"
            >
              <summary>provider_config (JSON)</summary>
              <textarea
                v-model="route.providerConfigText"
                class="field-input schema-json"
                spellcheck="false"
                aria-label="provider_config JSON"
                @input="providerConfigTextChanged(route)"
              ></textarea>
              <small v-if="route.providerConfigJsonError" class="form-error">
                {{ t(route.providerConfigJsonError) }}
              </small>
            </details>
          </div>
        </article>
      </div>
      <p v-else class="info-empty">{{ t('No model routes configured. Add a route or switch to Edit TOML.') }}</p>
    </template>

    <div class="model-config-actions">
      <button v-if="mode === 'form'" type="button" class="secondary-button" @click="addRoute">
        <Plus :size="14" /> {{ t('Add route') }}
      </button>
      <span v-if="notice" class="model-config-notice" role="status">{{ notice() }}</span>
      <button type="button" class="primary-button" :disabled="!canSave" @click="save">
        {{ saving ? t('Saving') : t('Save models') }}
      </button>
    </div>
    <ConfirmDialog :request="confirmRequest" @accept="confirmAccept" @dismiss="confirmDismiss" />
  </section>
</template>
