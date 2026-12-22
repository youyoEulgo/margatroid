<script setup lang="ts">
import { computed, onMounted, ref, watch } from "vue";
import { storeToRefs } from "pinia";
import {
  isAgentMessage,
  isRecord,
  isRequestAgentMessage,
  type AgentMessage,
  type BasicAgentMessage,
  type RequestAgentMessage,
} from "@/types/protocol";
import { useWorkbenchStore } from "@/stores/workbench";
import { imageSource } from "@/lib/images";
import { X } from "lucide-vue-next";
import ToolSchemaField from "@/components/ToolSchemaField.vue";

interface SchemaField {
  key: string;
  schema: Record<string, unknown>;
  required: boolean;
}

const BLOCK = "conversation";
const emit = defineEmits<{ close: [] }>();
const store = useWorkbenchStore();
const { selectedAgent, selectedAgentReady, toolDefinitions } =
  storeToRefs(store);
const tab = ref<"tools" | "session" | "initialization">("tools");
const busy = ref(false);

const tools = computed(() =>
  selectedAgent.value
    ? (toolDefinitions.value.get(selectedAgent.value) ?? [])
    : [],
);

const selectedToolAlias = ref("");
const selectedTool = computed(
  () =>
    tools.value.find((tool) => tool.alias === selectedToolAlias.value) ?? null,
);
const toolValues = ref<Record<string, unknown>>({});
const toolMessages = ref<AgentMessage[]>([]);
const toolError = ref("");

const schema = computed<Record<string, unknown>>(() =>
  isRecord(selectedTool.value?.input_schema)
    ? selectedTool.value.input_schema
    : {},
);
const schemaFields = computed<SchemaField[]>(() => {
  const properties = schema.value.properties;
  if (!isRecord(properties)) return [];
  const required = Array.isArray(schema.value.required)
    ? schema.value.required.filter(
        (value): value is string => typeof value === "string",
      )
    : [];
  return Object.entries(properties)
    .filter((entry): entry is [string, Record<string, unknown>] =>
      isRecord(entry[1]),
    )
    .map(([key, value]) => ({
      key,
      schema: value,
      required: required.includes(key),
    }));
});

function fieldType(field: SchemaField): string {
  const type = field.schema.type;
  return typeof type === "string"
    ? type
    : Array.isArray(type)
      ? String(type[0] ?? "")
      : "";
}

function enumOptions(values: unknown[]) {
  return values.map((value) => ({
    value: String(value),
    label: String(value),
  }));
}

function schemaDefault(schema: Record<string, unknown>): unknown {
  if ("default" in schema) return schema.default;
  if ("const" in schema) return schema.const;
  if (Array.isArray(schema.oneOf) && isRecord(schema.oneOf[0])) {
    const variant = schema.oneOf[0];
    const value: Record<string, unknown> = {};
    if (
      isRecord(variant.properties) &&
      isRecord(variant.properties.transport) &&
      "const" in variant.properties.transport
    )
      value.transport = variant.properties.transport.const;
    return value;
  }
  switch (typeof schema.type === "string" ? schema.type : "") {
    case "boolean":
      return false;
    case "array":
      return [];
    case "object":
      return {};
    default:
      return "";
  }
}

function resetTool() {
  toolValues.value = {};
  toolMessages.value = [];
  toolError.value = "";
  for (const field of schemaFields.value)
    toolValues.value[field.key] = schemaDefault(field.schema);
}

watch(selectedToolAlias, resetTool);

function setValue(field: SchemaField, value: unknown) {
  toolValues.value[field.key] = value;
}

function validateSchemaValue(
  schema: Record<string, unknown>,
  value: unknown,
  path: string,
): string | null {
  if (Array.isArray(schema.oneOf) && isRecord(value)) {
    const variant = schema.oneOf.find(
      (item) =>
        isRecord(item) &&
        (!isRecord(item.properties) ||
          !isRecord(item.properties.transport) ||
          !("const" in item.properties.transport) ||
          value.transport === item.properties.transport.const),
    );
    if (isRecord(variant)) return validateSchemaValue(variant, value, path);
  }
  if (
    typeof schema.type === "string" &&
    schema.type !== typeof value &&
    !(schema.type === "integer" && typeof value === "number")
  ) {
    return `${path} has the wrong type`;
  }
  if (typeof value === "string") {
    if (typeof schema.minLength === "number" && value.length < schema.minLength)
      return `${path} is too short`;
    if (typeof schema.maxLength === "number" && value.length > schema.maxLength)
      return `${path} is too long`;
    if (
      typeof schema.pattern === "string" &&
      !new RegExp(schema.pattern).test(value)
    )
      return `${path} does not match the required pattern`;
  }
  if (Array.isArray(value) && isRecord(schema.items)) {
    for (const [index, item] of value.entries()) {
      const issue = validateSchemaValue(
        schema.items,
        item,
        `${path}[${index}]`,
      );
      if (issue) return issue;
    }
  }
  if (isRecord(value) && isRecord(schema.properties)) {
    const required = Array.isArray(schema.required)
      ? schema.required.filter((key): key is string => typeof key === "string")
      : [];
    for (const key of required) {
      const child = value[key];
      if (child === undefined || child === null || child === "")
        return `${path}.${key} is required`;
    }
    for (const [key, child] of Object.entries(schema.properties)) {
      if (!isRecord(child) || !(key in value)) continue;
      const issue = validateSchemaValue(child, value[key], `${path}.${key}`);
      if (issue) return issue;
    }
  }
  return null;
}

const toolArgumentsPreview = computed(() => {
  const args: Record<string, unknown> = {};
  for (const field of schemaFields.value)
    args[field.key] = toolValues.value[field.key] ?? null;
  return JSON.stringify(args, null, 2);
});

const toolCallPreview = computed(() => {
  if (!selectedTool.value) return "";
  const args: Record<string, unknown> = {};
  for (const field of schemaFields.value)
    args[field.key] = toolValues.value[field.key] ?? null;
  return JSON.stringify(
    {
      type: "agent.tool.call",
      message: {
        address: selectedAgent.value,
        messages: [
          {
            type: "assistant",
            tool_calls: [
              {
                id: "ui-tool-1",
                tool_name: selectedTool.value.alias,
                arguments: JSON.stringify(args),
              },
            ],
          },
        ],
      },
    },
    null,
    2,
  );
});

async function invokeTool() {
  if (!selectedTool.value || !selectedAgentReady.value || busy.value) return;
  toolError.value = "";
  toolMessages.value = [];
  const args: Record<string, unknown> = {};
  for (const field of schemaFields.value) {
    const raw = toolValues.value[field.key];
    if (field.required && (raw === undefined || raw === null || raw === "")) {
      toolError.value = `Required field: ${field.key}`;
      return;
    }
    if (raw === undefined || raw === null || raw === "") continue;
    const issue = validateSchemaValue(field.schema, raw, field.key);
    if (issue) {
      toolError.value = issue;
      return;
    }
    args[field.key] = raw;
  }
  busy.value = true;
  try {
    const call = {
      id: `ui-tool-${Date.now()}`,
      tool_name: selectedTool.value.alias,
      arguments: JSON.stringify(args),
    };
    const messages: RequestAgentMessage[] = [
      { type: "assistant", tool_calls: [call] },
    ];
    const result = await store.callAgentTools(messages);
    toolMessages.value = result.filter(isAgentMessage);
    if (!toolMessages.value.length) toolMessages.value = [];
  } catch (error) {
    toolError.value =
      error instanceof Error ? error.message : "Tool call failed";
  } finally {
    busy.value = false;
  }
}

const importAlias = ref("");
const importLocator = ref("");
const importNotice = ref("");
const importBusy = ref(false);

async function importTool() {
  if (!selectedAgentReady.value || !importAlias.value.trim() || importBusy.value)
    return;
  importBusy.value = true;
  importNotice.value = "";
  try {
    await store.importAgentTool(
      importAlias.value.trim(),
      importLocator.value.trim(),
    );
    importNotice.value = "Tool imported.";
    importAlias.value = "";
    importLocator.value = "";
  } catch (error) {
    importNotice.value =
      error instanceof Error ? error.message : "Tool import failed";
  } finally {
    importBusy.value = false;
  }
}

const sessionExpression = ref(BLOCK);
const sessionMessages = ref<BasicAgentMessage[]>([]);
const sessionIndex = ref<number | null>(null);
const sessionDraft = ref("");
const sessionBlockDraft = ref("[]");
const sessionNotice = ref("");
const sessionLoading = ref(false);
const snapshots = ref<Record<string, unknown>[]>([]);
const timeline = ref<Record<string, unknown> | null>(null);
const snapshotLoading = ref(false);

const sessionExpressionPreview = computed(() =>
  JSON.stringify(
    {
      type: "agent.evaluate",
      message: {
        address: selectedAgent.value,
        expression: sessionExpression.value,
      },
    },
    null,
    2,
  ),
);

function setSessionIndex(index: number) {
  sessionIndex.value = index;
  const message = sessionMessages.value[index];
  sessionDraft.value = message ? JSON.stringify(message, null, 2) : "";
}

async function loadSession() {
  if (!selectedAgentReady.value || sessionLoading.value) return;
  sessionLoading.value = true;
  sessionNotice.value = "";
  try {
    const values = await store.evaluateAgent(sessionExpression.value);
    sessionMessages.value = values;
    sessionBlockDraft.value = JSON.stringify(values, null, 2);
    if (values.length) setSessionIndex(Math.max(0, values.length - 1));
    else {
      sessionIndex.value = null;
      sessionDraft.value = '{\n  "type": "user",\n  "content": ""\n}';
    }
  } catch (error) {
    sessionNotice.value =
      error instanceof Error ? error.message : "Could not evaluate expression";
  } finally {
    sessionLoading.value = false;
  }
}

function draftMessage(): RequestAgentMessage | null {
  try {
    const value: unknown = JSON.parse(sessionDraft.value);
    if (!isRequestAgentMessage(value)) throw new Error("invalid");
    return value;
  } catch {
    sessionNotice.value =
      "Message must be valid request AgentMessage JSON without sequence";
    return null;
  }
}

function blockMessages(): RequestAgentMessage[] | null {
  try {
    const value: unknown = JSON.parse(sessionBlockDraft.value);
    if (
      !Array.isArray(value) ||
      !value.every(isRequestAgentMessage) ||
      !value.every((item) => !("sequence" in item))
    )
      throw new Error("invalid");
    return value;
  } catch {
    sessionNotice.value =
      "Block content must be a JSON array of request AgentMessages without sequence";
    return null;
  }
}

async function appendSession() {
  const message = draftMessage();
  if (!message || busy.value) return;
  busy.value = true;
  sessionNotice.value = "";
  try {
    await store.appendAgentBlock(BLOCK, [message]);
    sessionNotice.value = "Message appended to conversation.";
    await loadSession();
  } catch (error) {
    sessionNotice.value =
      error instanceof Error ? error.message : "Block append failed";
  } finally {
    busy.value = false;
  }
}

async function replaceSessionBlock() {
  const messages = blockMessages();
  if (!messages || busy.value) return;
  busy.value = true;
  sessionNotice.value = "";
  try {
    await store.setAgentBlock(BLOCK, messages);
    sessionNotice.value = "Conversation block replaced.";
    await loadSession();
  } catch (error) {
    sessionNotice.value =
      error instanceof Error ? error.message : "Block replacement failed";
  } finally {
    busy.value = false;
  }
}

async function clearSessionBlock() {
  if (busy.value) return;
  busy.value = true;
  sessionNotice.value = "";
  try {
    await store.setAgentBlock(BLOCK, []);
    sessionNotice.value = "Conversation block cleared.";
    await loadSession();
  } catch (error) {
    sessionNotice.value =
      error instanceof Error ? error.message : "Block clear failed";
  } finally {
    busy.value = false;
  }
}

function snapshotIdOf(item: Record<string, unknown>): bigint | number | null {
  const value = item.snapshot_id;
  if (typeof value === "bigint") return value;
  if (typeof value === "number" && Number.isSafeInteger(value) && value >= 0)
    return value;
  if (typeof value === "string" && /^\d+$/u.test(value)) return BigInt(value);
  return null;
}

function readableField(item: Record<string, unknown>, key: string): string {
  const value = item[key];
  return value === null || value === undefined ? "null" : String(value);
}

async function loadSnapshots() {
  if (!selectedAgentReady.value || snapshotLoading.value) return;
  snapshotLoading.value = true;
  try {
    const data = await store.listAgentBlockSnapshots(BLOCK);
    timeline.value = data.timeline;
    snapshots.value = data.snapshots;
  } catch (error) {
    sessionNotice.value =
      error instanceof Error ? error.message : "Could not load snapshots";
  } finally {
    snapshotLoading.value = false;
  }
}

async function snapshotSession() {
  if (!selectedAgentReady.value || busy.value) return;
  busy.value = true;
  sessionNotice.value = "";
  try {
    await store.snapshotAgentBlock(BLOCK);
    sessionNotice.value = "Block snapshot created.";
    await loadSnapshots();
  } catch (error) {
    sessionNotice.value =
      error instanceof Error ? error.message : "Snapshot failed";
  } finally {
    busy.value = false;
  }
}

async function restoreSnapshot(item: Record<string, unknown>) {
  const id = snapshotIdOf(item);
  if (id === null || busy.value) return;
  busy.value = true;
  sessionNotice.value = "";
  try {
    await store.restoreAgentBlock(BLOCK, id);
    sessionNotice.value =
      "Block restored. Persisted history is unchanged.";
    await loadSnapshots();
    await loadSession();
  } catch (error) {
    sessionNotice.value =
      error instanceof Error ? error.message : "Block restore failed";
  } finally {
    busy.value = false;
  }
}

const sessionPreview = computed<AgentMessage | null>(() => {
  try {
    const parsed: unknown = JSON.parse(sessionDraft.value);
    if (isAgentMessage(parsed)) return parsed;
  } catch {
    // Ignore invalid draft; the preview falls back to the selected message.
  }
  if (sessionIndex.value !== null)
    return sessionMessages.value[sessionIndex.value] ?? null;
  return null;
});

interface CustomInitialization {
  tool: string;
  arguments: string;
}
const customItems = ref<CustomInitialization[]>([]);
const initializationNotice = ref("");

function defaultArguments(): string {
  return "{}";
}

async function loadInitialization() {
  if (!selectedAgentReady.value || busy.value) return;
  busy.value = true;
  initializationNotice.value = "";
  try {
    const config = await store.getAgentConfig();
    const initialization = isRecord(config.initialization)
      ? config.initialization
      : {};
    const custom = Array.isArray(initialization.custom)
      ? initialization.custom
      : [];
    customItems.value = custom
      .filter(isRecord)
      .map((item) => ({
        tool: typeof item.tool === "string" ? item.tool : "",
        arguments:
          typeof item.arguments === "string"
            ? item.arguments
            : JSON.stringify(item.arguments ?? {}),
      }));
  } catch (error) {
    initializationNotice.value =
      error instanceof Error
        ? error.message
        : "Could not load initialization";
  } finally {
    busy.value = false;
  }
}

function addCustom() {
  customItems.value.push({ tool: "", arguments: defaultArguments() });
}

function removeCustom(index: number) {
  customItems.value.splice(index, 1);
}

async function saveInitialization() {
  if (!selectedAgentReady.value || busy.value) return;
  initializationNotice.value = "";
  const items: CustomInitialization[] = [];
  for (const [index, item] of customItems.value.entries()) {
    if (!item.tool.trim()) {
      initializationNotice.value = `Entry ${index + 1}: tool alias is required`;
      return;
    }
    try {
      JSON.parse(item.arguments);
    } catch {
      initializationNotice.value = `Entry ${index + 1}: arguments must be valid JSON text`;
      return;
    }
    items.push({ tool: item.tool.trim(), arguments: item.arguments });
  }
  busy.value = true;
  try {
    await store.setAgentConfig("initialization.custom", items);
    initializationNotice.value =
      "Custom initialization saved; it applies on the next Driver start.";
  } catch (error) {
    initializationNotice.value =
      error instanceof Error
        ? error.message
        : "Initialization was not saved";
  } finally {
    busy.value = false;
  }
}

async function switchTab(next: "tools" | "session" | "initialization") {
  tab.value = next;
  if (next === "tools" && !selectedToolAlias.value && tools.value[0])
    selectedToolAlias.value = tools.value[0].alias;
  if (next === "session") {
    await loadSession();
    await loadSnapshots();
  }
  if (next === "initialization") await loadInitialization();
}

onMounted(() => {
  if (tools.value[0]) selectedToolAlias.value = tools.value[0].alias;
  void loadSession();
  void loadSnapshots();
});
</script>

<template>
  <div class="advanced-backdrop" @click.self="emit('close')">
    <section
      class="advanced-panel"
      role="dialog"
      aria-modal="true"
      aria-label="Advanced Driver operations"
    >
      <header class="advanced-header">
        <div>
          <span class="eyebrow">Driver</span>
          <h2>Advanced</h2>
        </div>
        <button
          class="icon-button"
          type="button"
          title="Close"
          @click="emit('close')"
        >
          <X :size="17" />
        </button>
      </header>
      <div class="advanced-tabs" role="tablist">
        <button
          v-for="item in [
            { id: 'tools', label: 'Tools' },
            { id: 'session', label: 'Context' },
            { id: 'initialization', label: 'Initialization' },
          ] as const"
          :key="item.id"
          type="button"
          :class="{ active: tab === item.id }"
          @click="switchTab(item.id)"
        >
          {{ item.label }}
        </button>
      </div>

      <div v-if="tab === 'tools'" class="advanced-split">
        <aside class="advanced-list">
          <button
            v-for="tool in tools"
            :key="tool.alias"
            type="button"
            :class="[
              'advanced-list-item',
              { active: tool.alias === selectedToolAlias },
            ]"
            @click="selectedToolAlias = tool.alias"
          >
            <strong>{{ tool.alias }}</strong>
            <span>{{ tool.description || "No description." }}</span>
          </button>
          <p v-if="!tools.length" class="advanced-empty">No tools loaded.</p>
          <details class="advanced-import">
            <summary>Import tool</summary>
            <label class="schema-field">
              <span>Alias</span>
              <input
                v-model="importAlias"
                class="field-input"
                placeholder="lookup"
                :disabled="importBusy"
              />
            </label>
            <label class="schema-field">
              <span>Locator</span>
              <input
                v-model="importLocator"
                class="field-input"
                placeholder="tool:margatroid/lookup:dev"
                :disabled="importBusy"
              />
            </label>
            <button
              type="button"
              class="secondary-button"
              :disabled="importBusy || !importAlias.trim() || !importLocator.trim()"
              @click="importTool"
            >
              {{ importBusy ? "Importing…" : "Import tool" }}
            </button>
            <p v-if="importNotice" class="advanced-notice">
              {{ importNotice }}
            </p>
          </details>
        </aside>
        <div v-if="selectedTool" class="advanced-editor">
          <div class="advanced-section-heading">
            <div>
              <strong>{{ selectedTool.alias }}</strong>
              <span>{{ selectedTool.script_path }}</span>
            </div>
            <button
              type="button"
              class="secondary-button"
              :disabled="busy"
              @click="invokeTool"
            >
              {{ busy ? "Calling…" : "Call tool" }}
            </button>
          </div>
          <p class="advanced-hint">{{ selectedTool.description }}</p>
          <div class="schema-grid">
            <label
              v-for="field in schemaFields"
              :key="field.key"
              class="schema-field"
            >
              <span>
                {{ field.key }}
                <em v-if="field.required">required</em>
              </span>
              <ToolSchemaField
                :schema="field.schema"
                :model-value="toolValues[field.key]"
                @update:model-value="setValue(field, $event)"
              />
              <small v-if="typeof field.schema.description === 'string'">{{
                field.schema.description
              }}</small>
            </label>
          </div>
          <div v-if="schemaFields.length" class="tool-args-preview">
            <div class="tool-args-preview-head">
              <span>Arguments JSON</span>
              <span>live</span>
            </div>
            <pre>{{ toolArgumentsPreview }}</pre>
          </div>
          <div class="tool-args-preview">
            <div class="tool-args-preview-head">
              <span>Tool call request preview</span>
              <span>named operation</span>
            </div>
            <pre>{{ toolCallPreview }}</pre>
          </div>
          <p v-if="!schemaFields.length" class="advanced-empty">
            This tool has no input schema; call it without arguments.
          </p>
          <p v-if="toolError" class="advanced-error">{{ toolError }}</p>
          <div v-if="toolMessages.length" class="advanced-results">
            <article
              v-for="(message, index) in toolMessages"
              :key="index"
              :class="[
                'advanced-result',
                { failed: message.type === 'tool_call' && message.failed },
              ]"
            >
              <strong>{{ message.type }}</strong>
              <pre v-if="'content' in message && message.content">{{
                message.content
              }}</pre>
              <pre v-else>{{ JSON.stringify(message, null, 2) }}</pre>
              <div
                v-if="message.type === 'tool_call' && message.data?.length"
                class="advanced-images"
              >
                <img
                  v-for="(image, imageIndex) in message.data"
                  :key="imageIndex"
                  :src="imageSource(image)"
                  alt="Tool result"
                />
              </div>
            </article>
          </div>
        </div>
        <div v-else class="advanced-editor">
          <p class="advanced-empty">Select a tool to call it.</p>
        </div>
      </div>

      <div v-else-if="tab === 'session'" class="advanced-session">
        <div class="advanced-section-heading">
          <div>
            <strong>{{ BLOCK }}</strong>
            <span>Live Driver context block</span>
          </div>
          <div class="advanced-actions">
            <button
              type="button"
              class="secondary-button"
              :disabled="sessionLoading"
              @click="loadSession"
            >
              {{ sessionLoading ? "Evaluating…" : "Evaluate" }}
            </button>
            <button
              type="button"
              class="secondary-button"
              :disabled="snapshotLoading"
              @click="loadSnapshots"
            >
              {{ snapshotLoading ? "Loading…" : "Snapshots" }}
            </button>
            <button
              type="button"
              class="secondary-button"
              :disabled="busy"
              @click="snapshotSession"
            >
              Snapshot
            </button>
          </div>
        </div>
        <label class="field-label">
          <span>Message expression</span>
          <input
            v-model="sessionExpression"
            class="field-input"
            spellcheck="false"
            placeholder="conversation[-8:]"
            aria-label="Message expression"
          />
        </label>
        <pre class="init-preview">{{ sessionExpressionPreview }}</pre>
        <p class="advanced-hint advanced-warning">
          Editing this block changes the Driver’s live inference context
          immediately. Block operations do not append history, wake the Agent
          or start inference. Only whole-block set or append are available.
        </p>
        <div class="advanced-split advanced-session-split">
          <aside class="advanced-list">
            <button
              v-for="(message, index) in sessionMessages"
              :key="index"
              type="button"
              :class="[
                'advanced-list-item',
                { active: sessionIndex === index },
              ]"
              @click="setSessionIndex(index)"
            >
              <strong>#{{ index }} · {{ message.type }}</strong>
              <span>{{
                ("content" in message && message.content) ||
                JSON.stringify(message).slice(0, 90)
              }}</span>
            </button>
            <p v-if="!sessionMessages.length" class="advanced-empty">
              Expression returned no messages.
            </p>
          </aside>
          <div class="advanced-editor">
            <div v-if="sessionPreview" class="session-preview">
              <div class="session-preview-meta">
                <span>{{ sessionPreview.type }}</span>
                <span
                  v-if="
                    'request_id' in sessionPreview && sessionPreview.request_id
                  "
                >
                  {{ sessionPreview.request_id }}
                </span>
              </div>
              <template
                v-if="'reasoning' in sessionPreview && sessionPreview.reasoning"
              >
                <span class="session-preview-label">reasoning</span>
                <pre class="session-preview-text">{{
                  sessionPreview.reasoning
                }}</pre>
              </template>
              <template
                v-if="'content' in sessionPreview && sessionPreview.content"
              >
                <span class="session-preview-label">content</span>
                <pre class="session-preview-text">{{
                  sessionPreview.content
                }}</pre>
              </template>
              <template v-if="sessionPreview.type === 'inject'">
                <span class="session-preview-label">messages</span>
                <pre class="session-preview-text">{{
                  JSON.stringify(sessionPreview.messages, null, 2)
                }}</pre>
              </template>
            </div>
            <details class="session-raw" open>
              <summary>Append one message</summary>
              <textarea
                v-model="sessionDraft"
                class="field-input schema-json advanced-session-json"
                spellcheck="false"
                aria-label="Message to append JSON"
              ></textarea>
              <div class="advanced-actions">
                <button
                  type="button"
                  class="secondary-button"
                  :disabled="busy"
                  @click="appendSession"
                >
                  Append to {{ BLOCK }}
                </button>
              </div>
            </details>
            <details class="session-raw">
              <summary>Replace whole {{ BLOCK }} block</summary>
              <textarea
                v-model="sessionBlockDraft"
                class="field-input schema-json advanced-session-json"
                spellcheck="false"
                aria-label="Whole block messages JSON"
              ></textarea>
              <div class="advanced-actions">
                <button
                  type="button"
                  class="secondary-button"
                  :disabled="busy"
                  @click="replaceSessionBlock"
                >
                  Set block
                </button>
                <button
                  type="button"
                  class="secondary-button advanced-danger"
                  :disabled="busy"
                  @click="clearSessionBlock"
                >
                  Clear block
                </button>
              </div>
            </details>
            <p v-if="sessionNotice" class="advanced-notice">
              {{ sessionNotice }}
            </p>
          </div>
        </div>
        <div class="advanced-section-heading">
          <div>
            <strong>Snapshots</strong>
            <span>Restore replaces the block timeline only; history is unchanged.</span>
          </div>
        </div>
        <p v-if="timeline" class="advanced-hint">
          timeline: {{ readableField(timeline, "file_name") }} · upstream
          {{ readableField(timeline, "upstream_id") }}
        </p>
        <div v-if="snapshots.length" class="advanced-custom-list">
          <article
            v-for="(snapshot, index) in snapshots"
            :key="index"
            class="advanced-custom-row"
          >
            <div class="advanced-custom-head">
              <strong>
                Snapshot
                {{ readableField(snapshot, "snapshot_id") }}
              </strong>
              <button
                type="button"
                class="secondary-button"
                :disabled="busy"
                @click="restoreSnapshot(snapshot)"
              >
                Restore
              </button>
            </div>
            <p class="advanced-hint">
              file: {{ readableField(snapshot, "file_name") }} · upstream:
              {{ readableField(snapshot, "upstream_id") }}
            </p>
          </article>
        </div>
        <p v-else class="advanced-empty">No snapshots for {{ BLOCK }}.</p>
      </div>

      <div v-else class="advanced-init">
        <div class="advanced-section-heading">
          <div>
            <strong>initialization.custom</strong>
            <span>Tool calls run after the Driver defaults on startup</span>
          </div>
          <div class="advanced-actions">
            <button
              type="button"
              class="secondary-button"
              :disabled="busy"
              @click="addCustom"
            >
              Add entry
            </button>
            <button
              type="button"
              class="primary-button"
              :disabled="busy"
              @click="saveInitialization"
            >
              {{ busy ? "Saving…" : "Save initialization" }}
            </button>
          </div>
        </div>
        <p class="advanced-hint">
          Each entry is a tool alias and its JSON argument string. Entries run
          after the Driver defaults on the next start.
        </p>
        <div class="advanced-custom-list">
          <article
            v-for="(item, index) in customItems"
            :key="index"
            class="advanced-custom-row"
          >
            <div class="advanced-custom-head">
              <strong>Entry {{ index + 1 }}</strong>
              <button
                type="button"
                class="advanced-remove"
                @click="removeCustom(index)"
              >
                Remove
              </button>
            </div>
            <div class="init-fields">
              <label>
                <span>Tool alias</span>
                <input
                  v-model="item.tool"
                  class="field-input"
                  placeholder="skill_register"
                />
              </label>
              <label class="init-wide">
                <span>Arguments JSON string</span>
                <textarea
                  v-model="item.arguments"
                  class="field-input schema-json init-arg-json"
                  spellcheck="false"
                  placeholder='{"path":"/skills/example/SKILL.md"}'
                ></textarea>
              </label>
            </div>
            <pre class="init-preview">{{
              JSON.stringify(
                { tool: item.tool, arguments: item.arguments },
                null,
                2,
              )
            }}</pre>
          </article>
          <p v-if="!customItems.length" class="advanced-empty">
            No custom initialization entries.
          </p>
        </div>
        <p v-if="initializationNotice" class="advanced-notice">
          {{ initializationNotice }}
        </p>
      </div>
    </section>
  </div>
</template>
