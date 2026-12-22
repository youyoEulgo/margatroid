<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref, watch } from "vue";
import { storeToRefs } from "pinia";
import {
  isAgentMessage,
  isRecord,
  isRequestAgentMessage,
  type AgentConfigDocument,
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
type PanelTab = "tools" | "session" | "snapshots" | "configuration";
const tab = ref<PanelTab>("tools");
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
    schema.type !== (Array.isArray(value) ? "array" : typeof value) &&
    !(schema.type === "integer" && Number.isInteger(value))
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
const sessionBlockDraft = ref<string | null>(null);
const sessionLoaded = ref(false);
const snapshotNotice = ref("");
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

// Never propagate a persisted row's history identity to a new write.
function writableCopy(message: BasicAgentMessage) {
  const copy = { ...message };
  delete copy.sequence;
  return copy;
}

function setSessionIndex(index: number) {
  sessionIndex.value = index;
  const message = sessionMessages.value[index];
  sessionDraft.value = message ? JSON.stringify(writableCopy(message), null, 2) : "";
}

async function loadSession() {
  if (!selectedAgentReady.value || sessionLoading.value) return;
  sessionLoading.value = true;
  sessionNotice.value = "";
  try {
    const values = await store.evaluateAgent(sessionExpression.value);
    sessionMessages.value = values;
    sessionLoaded.value = true;
    if (values.length) setSessionIndex(values.length - 1);
    else {
      sessionIndex.value = null;
      sessionDraft.value = JSON.stringify({ type: "user", content: "" }, null, 2);
    }
  } catch (error) {
    sessionNotice.value = error instanceof Error ? error.message : "Could not evaluate expression";
  } finally {
    sessionLoading.value = false;
  }
}

async function loadBlockDraft() {
  if (busy.value || !selectedAgentReady.value) return;
  if (sessionBlockDraft.value !== null && !window.confirm("Discard the replacement draft and reload conversation?")) return;
  busy.value = true;
  sessionNotice.value = "";
  sessionBlockDraft.value = null;
  try {
    const messages = await store.evaluateAgent(BLOCK);
    sessionBlockDraft.value = JSON.stringify(messages.map(writableCopy), null, 2);
  } catch (error) {
    sessionNotice.value = error instanceof Error ? error.message : "Could not read conversation";
  } finally {
    busy.value = false;
  }
}

async function refreshContext(notice: string) {
  sessionBlockDraft.value = null;
  sessionExpression.value = BLOCK;
  await loadSession();
  sessionNotice.value = [notice, sessionNotice.value].filter(Boolean).join(" ");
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
    if (sessionBlockDraft.value === null) return null;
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
  if (!message || busy.value || sessionLoading.value) return;
  if (sessionBlockDraft.value !== null && !window.confirm("Append this message and discard the replacement draft?")) return;
  busy.value = true;
  sessionNotice.value = "";
  try {
    await store.appendAgentBlock(BLOCK, [message]);
    await refreshContext("Message appended to conversation.");
  } catch (error) {
    sessionNotice.value =
      error instanceof Error ? error.message : "Block append failed";
  } finally {
    busy.value = false;
  }
}

async function replaceSessionBlock() {
  const messages = blockMessages();
  if (!messages || busy.value || sessionLoading.value) return;
  if (!window.confirm(`Replace all of conversation with ${messages.length} messages? This overwrites any newer context. History is unchanged.`)) return;
  busy.value = true;
  sessionNotice.value = "";
  try {
    await store.setAgentBlock(BLOCK, messages);
    await refreshContext("Conversation block replaced.");
  } catch (error) {
    sessionNotice.value =
      error instanceof Error ? error.message : "Block replacement failed";
  } finally {
    busy.value = false;
  }
}

async function clearSessionBlock() {
  if (busy.value || sessionLoading.value) return;
  if (!window.confirm("Clear all of conversation? The live context will be empty. History is unchanged.")) return;
  busy.value = true;
  sessionNotice.value = "";
  try {
    await store.setAgentBlock(BLOCK, []);
    await refreshContext("Conversation block cleared.");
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
    snapshotNotice.value =
      error instanceof Error ? error.message : "Could not load snapshots";
  } finally {
    snapshotLoading.value = false;
  }
}

async function snapshotSession() {
  if (!selectedAgentReady.value || busy.value) return;
  busy.value = true;
  snapshotNotice.value = "";
  try {
    await store.snapshotAgentBlock(BLOCK);
    snapshotNotice.value = "Block snapshot created.";
    await loadSnapshots();
  } catch (error) {
    snapshotNotice.value =
      error instanceof Error ? error.message : "Snapshot failed";
  } finally {
    busy.value = false;
  }
}

async function restoreSnapshot(item: Record<string, unknown>) {
  const id = snapshotIdOf(item);
  if (id === null || busy.value || snapshotLoading.value) return;
  if (!window.confirm(`Restore snapshot ${id} over conversation and discard any replacement draft? History is unchanged.`)) return;
  busy.value = true;
  snapshotNotice.value = "";
  try {
    await store.restoreAgentBlock(BLOCK, id);
    snapshotNotice.value =
      "Block restored. Persisted history is unchanged.";
    await loadSnapshots();
    sessionBlockDraft.value = null;
    sessionLoaded.value = false;
    sessionExpression.value = BLOCK;
    sessionMessages.value = [];
    sessionDraft.value = "";
    sessionIndex.value = null;
  } catch (error) {
    snapshotNotice.value =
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

const config = ref<AgentConfigDocument | null>(null);
const draft = ref("");
const configStatus = ref("");
const configError = ref("");
const configBusy = ref(false);
const conflict = ref(false);
const editor = ref<HTMLTextAreaElement | null>(null);
const scrollTop = ref(0);
const dirty = computed(() => !!config.value && draft.value !== config.value.content);
const lineCount = computed(() => draft.value.split("\n").length);
const lineNumbers = computed(() => Array.from({ length: lineCount.value }, (_, i) => i + 1).join("\n"));
const checkConfigTarget = ref<() => void>();

function requestClose() {
  if (configBusy.value) return;
  if (!dirty.value || window.confirm("Discard unsaved changes to setting.toml?")) emit("close");
}
function onEscape(event: KeyboardEvent) {
  if (event.key === "Escape" && !event.isComposing) requestClose();
}
function setDocument(file: AgentConfigDocument) {
  config.value = file;
  draft.value = file.content;
  conflict.value = false;
}
async function readConfig() {
  if (configBusy.value) return;
  if (dirty.value && !window.confirm("Discard your draft and reload setting.toml from the Agent?")) return;
  configBusy.value = true;
  configStatus.value = "Reading setting.toml…";
  configError.value = "";
  try {
    const check = store.captureAgentTarget();
    const file = await store.readAgentConfig();
    check();
    checkConfigTarget.value = check;
    setDocument(file);
    scrollTop.value = 0;
    if (editor.value) editor.value.scrollTop = 0;
  } catch (error) {
    checkConfigTarget.value = undefined;
    configError.value = error instanceof Error ? error.message : "Cannot read setting.toml";
  } finally {
    configBusy.value = false;
    configStatus.value = "";
  }
}
function editConfig(event: Event) {
  const text = (event.target as HTMLTextAreaElement).value;
  // Textareas normalize line endings even when the original document uses CRLF.
  draft.value = config.value?.content.includes("\r\n") ? text.replaceAll("\n", "\r\n") : text;
  configStatus.value = "";
  if (!conflict.value) configError.value = "";
}
async function saveConfig() {
  if (!config.value || !checkConfigTarget.value || !dirty.value || configBusy.value || conflict.value) return;
  const text = draft.value;
  if (new TextEncoder().encode(text).length > 1048576) {
    configError.value = "The configuration exceeds the 1 MiB limit.";
    return;
  }
  configBusy.value = true;
  configStatus.value = "Validating and saving…";
  configError.value = "";
  let saved = false;
  try {
    checkConfigTarget.value();
    await store.updateAgentConfig(text, config.value.revision);
    saved = true;
    checkConfigTarget.value();
    const file = await store.readAgentConfig();
    checkConfigTarget.value();
    if (file.content !== text) {
      conflict.value = true;
      throw new Error("Another writer changed the file after saving. Copy your draft before reloading.");
    }
    setDocument(file);
    configStatus.value = "Saved. Active model and sandbox unchanged.";
  } catch (error) {
    configStatus.value = "";
    if (saved) checkConfigTarget.value = undefined;
    if (isRecord(error) && error.code === "ConfigConflict") {
      conflict.value = true;
      configError.value = "The Agent configuration changed. Your draft is intact. Copy it before reloading to review the latest file.";
    } else {
      const detail = error instanceof Error ? error.message : "Configuration request failed";
      configError.value = saved ? `Saved, but verification failed. Reload before saving again. ${detail}` : detail;
    }
  } finally {
    configBusy.value = false;
  }
}

async function switchTab(next: PanelTab) {
  if (busy.value || sessionLoading.value || snapshotLoading.value) return;
  tab.value = next;
  if (next === "tools" && !selectedToolAlias.value && tools.value[0])
    selectedToolAlias.value = tools.value[0].alias;
  if (next === "session" && !sessionLoaded.value) await loadSession();
  if (next === "snapshots") {
    snapshotNotice.value = "";
    await loadSnapshots();
  }
  if (next === "configuration" && !config.value) await readConfig();
}

onBeforeUnmount(() => document.removeEventListener("keydown", onEscape));
onMounted(() => {
  document.addEventListener("keydown", onEscape);
  if (tools.value[0]) selectedToolAlias.value = tools.value[0].alias;
});
</script>

<template>
  <div class="advanced-backdrop" @click.self="requestClose">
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
          :disabled="configBusy"
          @click="requestClose"
        >
          <X :size="17" />
        </button>
      </header>
      <div class="advanced-tabs" role="tablist">
        <button
          v-for="item in [
            { id: 'tools', label: 'Tools' },
            { id: 'session', label: 'Context' },
            { id: 'snapshots', label: 'Snapshots' },
            { id: 'configuration', label: 'Configuration' },
          ] as const"
          :key="item.id"
          type="button"
          :class="{ active: tab === item.id }"
          :disabled="busy || snapshotLoading || sessionLoading || configBusy"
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
            :disabled="busy"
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
              :disabled="sessionLoading || busy"
              @click="loadSession"
            >
              {{ sessionLoading ? "Evaluating…" : "Evaluate" }}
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
        <p v-if="sessionNotice" role="status" class="advanced-notice">{{ sessionNotice }}</p>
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
                  :disabled="busy || sessionLoading"
                  @click="appendSession"
                >
                  Append to {{ BLOCK }}
                </button>
              </div>
            </details>
            <details class="session-raw">
              <summary>Replace whole {{ BLOCK }} block</summary>
              <button type="button" class="secondary-button" :disabled="busy || sessionLoading" @click="loadBlockDraft">
                {{ sessionBlockDraft === null ? "Load full conversation" : "Reload full conversation" }}
              </button>
              <textarea
                v-if="sessionBlockDraft !== null"
                v-model="sessionBlockDraft"
                class="field-input schema-json advanced-session-json"
                spellcheck="false"
                aria-label="Whole block messages JSON"
              ></textarea>
              <div class="advanced-actions">
                <button
                  type="button"
                  class="secondary-button"
                  :disabled="busy || sessionLoading || sessionBlockDraft === null"
                  @click="replaceSessionBlock"
                >
                  Set block
                </button>
                <button
                  type="button"
                  class="secondary-button advanced-danger"
                  :disabled="busy || sessionLoading"
                  @click="clearSessionBlock"
                >
                  Clear block
                </button>
              </div>
            </details>
          </div>
        </div>
      </div>
      <div v-else-if="tab === 'snapshots'" class="advanced-session">
        <div class="advanced-section-heading">
          <div>
            <strong>Snapshots · {{ BLOCK }}</strong>
            <span>Restore replaces the block timeline only; history is unchanged.</span>
          </div>
          <div class="advanced-actions">
            <button
              type="button"
              class="secondary-button"
              :disabled="busy || snapshotLoading"
              @click="switchTab('snapshots')"
            >
              {{ snapshotLoading ? "Loading…" : "Refresh" }}
            </button>
            <button
              type="button"
              class="secondary-button"
              :disabled="busy || snapshotLoading"
              @click="snapshotSession"
            >
              Snapshot
            </button>
          </div>
        </div>
        <p v-if="snapshotNotice" role="status" class="advanced-notice">{{ snapshotNotice }}</p>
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

      <div v-else class="advanced-init agent-config">
        <div class="advanced-section-heading">
          <div>
            <strong>setting.toml {{ dirty ? '· Unsaved' : '' }}</strong>
            <span>{{ selectedAgent }} · {{ lineCount }} lines</span>
          </div>
          <div class="advanced-actions">
            <button type="button" class="secondary-button" :disabled="configBusy" @click="readConfig">Reload</button>
            <button type="button" class="primary-button"
              :disabled="configBusy || !dirty || conflict || !checkConfigTarget || !selectedAgentReady"
              @click="saveConfig">Save file</button>
          </div>
        </div>
        <p class="advanced-hint">Edits the entire Agent configuration, including startup tools. Saving does not restart the Driver. Use Resources to switch the active sandbox.</p>
        <div v-if="config" class="config-source">
          <div class="config-gutter" aria-hidden="true">
            <pre :style="{ transform: `translateY(-${scrollTop}px)` }">{{ lineNumbers }}</pre>
          </div>
          <textarea ref="editor" aria-label="Agent configuration TOML" :value="draft"
            :readonly="configBusy" wrap="off" spellcheck="false" autocapitalize="off" autocomplete="off"
            @input="editConfig" @scroll="scrollTop = editor?.scrollTop ?? 0" />
        </div>
        <p v-if="configError" class="advanced-error" role="alert">{{ configError }}</p>
        <p v-if="configStatus" class="advanced-notice" role="status">{{ configStatus }}</p>
      </div>
    </section>
  </div>
</template>

<style scoped>
.agent-config { gap: 12px; }
.config-source {
  display: grid;
  flex: 1 0 180px;
  grid-template-columns: auto minmax(0, 1fr);
  overflow: hidden;
  border: 1px solid var(--mg-border);
  border-radius: 10px;
  background: var(--mg-bg-base);
}
.config-source:focus-within { border-color: var(--mg-brand); }
.config-gutter {
  overflow: hidden;
  background: var(--mg-bg-subtle);
  color: var(--mg-text-tertiary);
  text-align: right;
  user-select: none;
  contain: size;
  width: 7ch;
}
.config-source pre, .config-source textarea {
  margin: 0;
  padding: 12px;
  font: 12px/20px var(--mg-font-mono);
}
.config-source textarea {
  min-height: 0;
  border: 0;
  outline: none;
  resize: none;
  color: var(--mg-text-primary);
  background: transparent;
  tab-size: 2;
}
.advanced-error { overflow-wrap: anywhere; }
</style>
