<script setup lang="ts">
import { t } from '@/i18n';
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
import MediaPreview from "@/components/MediaPreview.vue";
import { X } from "lucide-vue-next";
import ConfirmDialog from "@/components/ConfirmDialog.vue";
import SnapshotToolbar from "@/components/SnapshotToolbar.vue";
import ToolSchemaField from "@/components/ToolSchemaField.vue";
import { confirmCurrent, useConfirm } from "@/lib/confirm";

interface SchemaField {
  key: string;
  schema: Record<string, unknown>;
  required: boolean;
}

const BLOCK = "recent";
const emit = defineEmits<{ close: [] }>();
const store = useWorkbenchStore();
const { selectedAgent, selectedAgentReady, toolDefinitions } =
  storeToRefs(store);
type PanelTab = "tools" | "session" | "snapshots" | "configuration";
const tab = ref<PanelTab>("tools");
const busy = ref(false);

const {
  request: confirmRequest,
  ask: askConfirm,
  accept: confirmAccept,
  dismiss: confirmDismiss,
} = useConfirm();

// Every operation stays bound to the Agent that was selected when it was asked.
function captureTarget(notice: typeof sessionNotice): (() => void) | null {
  try {
    return store.captureAgentTarget();
  } catch (error) {
    notice.value = error instanceof Error ? error.message : t('Request failed');
    return null;
  }
}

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
    return t('{path} has the wrong type', { path });
  }
  if (typeof value === "string") {
    if (typeof schema.minLength === "number" && value.length < schema.minLength)
      return t('{path} is too short', { path });
    if (typeof schema.maxLength === "number" && value.length > schema.maxLength)
      return t('{path} is too long', { path });
    if (
      typeof schema.pattern === "string" &&
      !new RegExp(schema.pattern).test(value)
    )
      return t('{path} does not match the required pattern', { path });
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
        return t('{path} is required', { path: `${path}.${key}` });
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
      toolError.value = t('Required field: {field}', { field: field.key });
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
      error instanceof Error ? error.message : t('Tool call failed');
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
    importNotice.value = t('Tool imported.');
    importAlias.value = "";
    importLocator.value = "";
  } catch (error) {
    importNotice.value =
      error instanceof Error ? error.message : t('Tool import failed');
  } finally {
    importBusy.value = false;
  }
}

const sessionExpression = ref(BLOCK);
const sessionMessages = ref<BasicAgentMessage[]>([]);
const sessionIndex = ref<number | null>(null);
const sessionDraft = ref("");
type EditMode = "new" | "copy" | "replace" | "single";
const editMode = ref<EditMode | null>(null);
const rawMode = ref(false);
const blockRevision = ref("");
let checkBlockTarget: (() => void) | undefined;
const canEditRow = computed(() => !!blockRevision.value && sessionExpression.value.trim() === BLOCK);
const originalDraft = ref("");
const resultExpression = ref("");
const sessionChanged = computed(() => editMode.value !== null && sessionDraft.value !== originalDraft.value);
const sessionLoaded = ref(false);
const snapshotNotice = ref("");
const sessionNotice = ref("");
const sessionLoading = ref(false);
const snapshots = ref<Record<string, unknown>[]>([]);
const timeline = ref<Record<string, unknown> | null>(null);
const snapshotLoading = ref(false);

const sessionExpressionPreview = computed(() =>
  JSON.stringify(
    sessionExpression.value.trim() === BLOCK ? {
      type: "agent.block.read",
      message: { address: selectedAgent.value, block: BLOCK },
    } : {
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

// Copy a displayed message without mutating the evaluated response object.
function writableCopy(message: BasicAgentMessage): RequestAgentMessage {
  return { ...message };
}

function startEdit(mode: EditMode, value: unknown) {
  sessionNotice.value = "";
  rawMode.value = mode !== "single" || !isRecord(value) || typeof value.content !== "string";
  originalDraft.value = JSON.stringify(value, null, 2);
  sessionDraft.value = originalDraft.value;
  editMode.value = mode;
}

const draftContent = computed({
  get: () => JSON.parse(sessionDraft.value).content as string,
  set: (content: string) => {
    sessionDraft.value = JSON.stringify({ ...JSON.parse(sessionDraft.value), content }, null, 2);
  },
});

function toggleRawMode() {
  if (rawMode.value) {
    const message = draftMessage();
    if (!message) return;
    if (typeof message.content !== "string") {
      sessionNotice.value = t('This message has no text content. Edit the JSON instead.');
      return;
    }
  }
  sessionNotice.value = "";
  rawMode.value = !rawMode.value;
}

function endEdit() {
  editMode.value = null;
  originalDraft.value = "";
  sessionDraft.value = "";
  sessionNotice.value = "";
}

async function cancelEdit() {
  if (
    sessionChanged.value &&
    !(await confirmCurrent(
      askConfirm,
      { title: t('Discard this context draft?'), confirmLabel: t('Discard'), danger: true },
      () => [editMode.value, sessionDraft.value],
    ))
  )
    return;
  endEdit();
}

async function loadSession(preferredIndex?: number) {
  if (!selectedAgentReady.value || sessionLoading.value || editMode.value) return;
  sessionLoading.value = true;
  sessionNotice.value = "";
  const expression = sessionExpression.value.trim();
  blockRevision.value = "";
  checkBlockTarget = undefined;
  try {
    const check = store.captureAgentTarget();
    const block = expression === BLOCK ? await store.readAgentBlock(BLOCK) : null;
    const values = block ? block.messages : await store.evaluateAgent(expression);
    check();
    if (block) {
      blockRevision.value = block.revision;
      checkBlockTarget = check;
    }
    resultExpression.value = expression;
    sessionMessages.value = values;
    sessionLoaded.value = true;
    sessionIndex.value = values.length ? Math.min(preferredIndex ?? values.length - 1, values.length - 1) : null;
  } catch (error) {
    sessionNotice.value = error instanceof Error ? error.message : t('Could not evaluate expression');
  } finally {
    sessionLoading.value = false;
  }
}

async function loadBlockDraft() {
  if (busy.value || !selectedAgentReady.value) return;
  busy.value = true;
  sessionNotice.value = "";
  try {
    const block = await store.readAgentBlock(BLOCK);
    sessionMessages.value = block.messages;
    blockRevision.value = block.revision;
    sessionIndex.value = null;
    startEdit("replace", block.messages.map(writableCopy));
  } catch (error) {
    sessionNotice.value = error instanceof Error ? error.message : t('Could not read the Block');
  } finally {
    busy.value = false;
  }
}

async function refreshContext(notice: string, preferredIndex?: number) {
  endEdit();
  sessionExpression.value = BLOCK;
  await loadSession(preferredIndex);
  sessionNotice.value = [notice, sessionNotice.value].filter(Boolean).join(" ");
}

async function changeSelected(remove: boolean) {
  const index = sessionIndex.value;
  const row = sessionPreview.value;
  const check = checkBlockTarget;
  if (index === null || !row || !canEditRow.value || !check || busy.value || sessionLoading.value) return;
  const replacement = remove ? null : draftMessage();
  if (!remove && !replacement) return;
  if (
    remove &&
    !(await confirmCurrent(
      askConfirm,
      {
        title: t('Delete message #{index} ({type}) from the {block} Block?', { index, type: row.type, block: BLOCK }),
        confirmLabel: t('Delete'),
        danger: true,
      },
      () => [checkBlockTarget, blockRevision.value, sessionIndex.value, sessionMessages.value, selectedAgent.value],
    ))
  )
    return;
  if (busy.value || sessionLoading.value) return;
  busy.value = true;
  sessionNotice.value = "";
  try {
    check();
    await store.editAgentBlockMessage(BLOCK, index, blockRevision.value, replacement);
    await refreshContext(remove ? t('Message #{index} deleted.', { index }) : t('Message #{index} updated.', { index }), index);
    void store.refreshAgentView();
  } catch (error) {
    if (isRecord(error) && error.code === "BlockConflict") {
      blockRevision.value = "";
      sessionNotice.value = remove
        ? t('Context changed. Reload the Block and select the message again.')
        : t('Context changed. Copy your draft, cancel and reload the Block before editing again.');
    } else {
      sessionNotice.value = error instanceof Error ? error.message : t('Message change not confirmed');
    }
  } finally {
    busy.value = false;
  }
}

function draftMessage(): RequestAgentMessage | null {
  try {
    const value: unknown = JSON.parse(sessionDraft.value);
    if (!isRequestAgentMessage(value)) throw new Error("invalid");
    return value;
  } catch {
    sessionNotice.value =
      t('Message must be valid request AgentMessage JSON without sequence');
    return null;
  }
}

function blockMessages(): RequestAgentMessage[] | null {
  try {
    const value: unknown = JSON.parse(sessionDraft.value);
    if (
      !Array.isArray(value) ||
      !value.every(isRequestAgentMessage)
    )
      throw new Error("invalid");
    return value;
  } catch {
    sessionNotice.value =
      t('Block content must be a JSON array of request AgentMessages without sequence');
    return null;
  }
}

async function appendSession() {
  const message = draftMessage();
  if (!message || busy.value || sessionLoading.value) return;
  busy.value = true;
  sessionNotice.value = "";
  try {
    await store.appendAgentBlock(BLOCK, [message]);
    await refreshContext(t('Message appended to the Block.'));
    void store.refreshAgentView();
  } catch (error) {
    sessionNotice.value =
      error instanceof Error ? error.message : t('Block append failed');
  } finally {
    busy.value = false;
  }
}

async function replaceSessionBlock() {
  const messages = blockMessages();
  if (!messages || busy.value || sessionLoading.value) return;
  const target = captureTarget(sessionNotice);
  if (!target) return;
  if (
    !(await confirmCurrent(
      askConfirm,
      {
        title: t('Replace all of {block} with {count} messages? This overwrites any newer context.', { block: BLOCK, count: messages.length }),
        confirmLabel: t('Replace'),
        danger: true,
      },
      () => [editMode.value, sessionDraft.value, blockRevision.value, selectedAgent.value],
    ))
  )
    return;
  if (busy.value || sessionLoading.value) return;
  busy.value = true;
  sessionNotice.value = "";
  try {
    target();
    await store.setAgentBlock(BLOCK, messages);
    await refreshContext(t('Block replaced.'));
    void store.refreshAgentView();
  } catch (error) {
    sessionNotice.value =
      error instanceof Error ? error.message : t('Block replacement failed');
  } finally {
    busy.value = false;
  }
}

async function clearSessionBlock() {
  if (busy.value || sessionLoading.value) return;
  const target = captureTarget(sessionNotice);
  if (!target) return;
  if (
    !(await confirmCurrent(
      askConfirm,
      {
        title: t('Clear all of {block}? The live context will be empty.', { block: BLOCK }),
        confirmLabel: t('Clear'),
        danger: true,
      },
      () => [editMode.value, sessionDraft.value, blockRevision.value, selectedAgent.value],
    ))
  )
    return;
  if (busy.value || sessionLoading.value) return;
  busy.value = true;
  sessionNotice.value = "";
  try {
    target();
    await store.setAgentBlock(BLOCK, []);
    await refreshContext(t('Block cleared.'));
    void store.refreshAgentView();
  } catch (error) {
    sessionNotice.value =
      error instanceof Error ? error.message : t('Block clear failed');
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

const snapshotName = ref("");

async function loadSnapshots() {
  if (!selectedAgentReady.value || snapshotLoading.value) return;
  snapshotLoading.value = true;
  try {
    const data = await store.listAgentBlockSnapshots();
    timeline.value = data.timeline;
    snapshots.value = data.snapshots;
  } catch (error) {
    snapshotNotice.value =
      error instanceof Error ? error.message : t('Could not load snapshots');
  } finally {
    snapshotLoading.value = false;
  }
}

async function snapshotSession() {
  if (!selectedAgentReady.value || busy.value) return;
  busy.value = true;
  snapshotNotice.value = "";
  try {
    const name = snapshotName.value.trim() || undefined;
    await store.snapshotAgentBlock(name);
    snapshotName.value = "";
    snapshotNotice.value = t('Snapshot created for all Blocks.');
    await loadSnapshots();
  } catch (error) {
    snapshotNotice.value =
      error instanceof Error ? error.message : t('Snapshot failed');
  } finally {
    busy.value = false;
  }
}

async function restoreSnapshot(item: Record<string, unknown>) {
  const id = snapshotIdOf(item);
  if (id === null || busy.value || snapshotLoading.value) return;
  const target = captureTarget(snapshotNotice);
  if (!target) return;
  if (
    !(await confirmCurrent(
      askConfirm,
      {
        title: t('Restore snapshot {id} over every Block for this Agent? Settings, model usage and running tasks are not rolled back.', { id: String(id) }),
        confirmLabel: t('Restore'),
        danger: true,
      },
      () => [id, selectedAgent.value, snapshots.value],
    ))
  )
    return;
  if (busy.value || snapshotLoading.value) return;
  busy.value = true;
  snapshotNotice.value = "";
  try {
    target();
    await store.restoreAgentBlock(id);
    snapshotNotice.value =
      t('All Blocks restored. Settings, model usage and running tasks are unchanged.');
    await loadSnapshots();
    endEdit();
    sessionLoaded.value = false;
    sessionExpression.value = BLOCK;
    await loadSession();
    void store.refreshAgentView();
  } catch (error) {
    snapshotNotice.value =
      error instanceof Error ? error.message : t('Block restore failed');
  } finally {
    busy.value = false;
  }
}

const sessionPreview = computed(() =>
  sessionIndex.value === null ? null : sessionMessages.value[sessionIndex.value] ?? null,
);

const config = ref<AgentConfigDocument | null>(null);
const draft = ref("");
const configStatus = ref("");
const configError = ref("");
const configBusy = ref(false);
const conflict = ref(false);
const latestConfig = ref<AgentConfigDocument | null>(null);
const editor = ref<HTMLTextAreaElement | null>(null);
const scrollTop = ref(0);
const dirty = computed(() => !!config.value && draft.value !== config.value.content);
const lineCount = computed(() => draft.value.split("\n").length);
const lineNumbers = computed(() => Array.from({ length: lineCount.value }, (_, i) => i + 1).join("\n"));
const checkConfigTarget = ref<() => void>();

async function requestClose() {
  if (configBusy.value) return;
  if (
    sessionChanged.value &&
    !(await confirmCurrent(
      askConfirm,
      { title: t('Discard this context draft?'), confirmLabel: t('Discard'), danger: true },
      () => [editMode.value, sessionDraft.value],
    ))
  )
    return;
  if (
    dirty.value &&
    !(await confirmCurrent(
      askConfirm,
      { title: t('Discard unsaved changes to configuration?'), confirmLabel: t('Discard'), danger: true },
      () => [config.value, draft.value],
    ))
  )
    return;
  if (configBusy.value) return;
  emit("close");
}
function onEscape(event: KeyboardEvent) {
  // A pending confirmation answers Escape itself; the panel stays open behind it.
  if (event.key !== "Escape" || event.isComposing || confirmRequest.value) return;
  void requestClose();
}
function setDocument(file: AgentConfigDocument) {
  config.value = file;
  draft.value = file.content;
  conflict.value = false;
  latestConfig.value = null;
}
async function readConfig() {
  if (configBusy.value) return;
  if (
    dirty.value &&
    !(await confirmCurrent(
      askConfirm,
      { title: t('Discard your draft and reload configuration from the Agent?'), confirmLabel: t('Discard'), danger: true },
      () => [config.value, draft.value, selectedAgent.value],
    ))
  )
    return;
  configBusy.value = true;
  configStatus.value = t('Reading configuration…');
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
    configError.value = error instanceof Error ? error.message : t('Cannot read configuration');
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
    configError.value = t('The configuration exceeds the 1 MiB limit.');
    return;
  }
  configBusy.value = true;
  configStatus.value = t('Validating and saving…');
  configError.value = "";
  let saved = false;
  try {
    checkConfigTarget.value();
    await store.updateAgentConfig(text, config.value.revision);
    saved = true;
    checkConfigTarget.value();
    const file = await store.readAgentConfig();
    checkConfigTarget.value();
    // The server renders merged TOML; whitespace and comments do not round-trip.
    if (draft.value === text) {
      setDocument(file);
      configStatus.value = t('Saved. Active model and sandbox unchanged.');
    } else {
      // Keep newer edits while moving the saved baseline to the reread file.
      config.value = file;
      configError.value = "";
      configStatus.value = t('Saved; newer edits remain unsaved.');
    }
  } catch (error) {
    configStatus.value = "";
    if (saved) checkConfigTarget.value = undefined;
    if (isRecord(error) && error.code === "ConfigConflict") {
      conflict.value = true;
      configError.value = t('The Agent configuration changed. Your draft is intact. Compare the latest configuration, then reload and merge your edits before saving.');
      try {
        const latest = await store.readAgentConfig();
        checkConfigTarget.value?.();
        latestConfig.value = latest;
      } catch {
        latestConfig.value = null;
      }
    } else {
      const detail = error instanceof Error ? error.message : t('Configuration request failed');
      configError.value = saved ? t('Saved, but verification failed. Reload before saving again. {detail}', { detail }) : detail;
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
      :aria-label="t('Advanced Driver operations')"
    >
      <header class="advanced-header">
        <div>
          <span class="eyebrow">Driver</span>
          <h2>{{ t('Advanced') }}</h2>
        </div>
        <button
          class="icon-button"
          type="button"
          :title="t('Close')"
          :disabled="configBusy"
          @click="requestClose"
        >
          <X :size="17" />
        </button>
      </header>
      <div class="advanced-tabs" role="tablist">
        <button
          v-for="item in [
            { id: 'tools', label: t('Tools') },
            { id: 'session', label: t('Context') },
            { id: 'snapshots', label: t('Snapshots') },
            { id: 'configuration', label: t('Configuration') },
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
            :title="tool.description"
            @click="selectedToolAlias = tool.alias"
          >
            <strong>{{ tool.alias }}</strong>
          </button>
          <p v-if="!tools.length" class="advanced-empty">{{ t('No tools loaded.') }}</p>
          <details class="advanced-import">
            <summary>{{ t('Import tool') }}</summary>
            <label class="schema-field">
              <span>{{ t('Alias') }}</span>
              <input
                v-model="importAlias"
                class="field-input"
                placeholder="lookup"
                :disabled="importBusy"
              />
            </label>
            <label class="schema-field">
              <span>{{ t('Locator') }}</span>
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
              {{ importBusy ? t('Importing') : t('Import tool') }}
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
              {{ busy ? t('Calling') : t('Call tool') }}
            </button>
          </div>
          <p class="advanced-hint">{{ selectedTool.description || t('No description.') }}</p>
          <div class="schema-grid">
            <label
              v-for="field in schemaFields"
              :key="field.key"
              class="schema-field"
            >
              <span>
                {{ field.key }}
                <em v-if="field.required">{{ t('required') }}</em>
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
              <span>{{ t('Arguments JSON') }}</span>
              <span>{{ t('live') }}</span>
            </div>
            <pre>{{ toolArgumentsPreview }}</pre>
          </div>
          <div class="tool-args-preview">
            <div class="tool-args-preview-head">
              <span>{{ t('Tool call request preview') }}</span>
              <span>{{ t('named operation') }}</span>
            </div>
            <pre>{{ toolCallPreview }}</pre>
          </div>
          <p v-if="!schemaFields.length" class="advanced-empty">
            {{ t('This tool has no input schema; call it without arguments.') }}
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
              <pre v-else-if="!('data' in message && message.data?.length)">{{ JSON.stringify(message, null, 2) }}</pre>
              <div
                v-if="'data' in message && message.data?.length"
                class="advanced-images"
                :aria-label="t('Tool result attachments')"
              >
                <MediaPreview
                  v-for="(item, itemIndex) in message.data"
                  :key="itemIndex"
                  :item="item"
                  :number="itemIndex + 1"
                />
              </div>
            </article>
          </div>
        </div>
        <div v-else class="advanced-editor">
          <p class="advanced-empty">{{ t('Select a tool to call it.') }}</p>
        </div>
      </div>

      <div v-else-if="tab === 'session'" class="advanced-session">
        <div v-if="editMode" class="context-edit">
          <div class="advanced-section-heading">
            <div>
              <strong v-if="editMode === 'single'">{{ t('Edit message #{index}', { index: sessionIndex ?? '–' }) }} · {{ sessionPreview?.type }}</strong>
              <strong v-else>{{ editMode === 'replace' ? t('Replace entire {block}', { block: BLOCK }) : editMode === 'copy' ? t('Append a copy') : t('Append a new message') }}</strong>
              <span>{{ editMode === 'single' ? t('Updates only this message in {block}.', { block: BLOCK }) : editMode === 'replace' ? t('Full Block · JSON array') : t('One message · JSON object') }}</span>
            </div>
            <div class="advanced-actions">
              <button type="button" class="secondary-button" :disabled="busy" @click="cancelEdit">{{ t('Cancel') }}</button>
              <button v-if="editMode === 'single'" type="button" class="primary-button"
                :disabled="busy || !canEditRow || !sessionChanged" @click="changeSelected(false)">{{ t('Save message') }}</button>
              <button v-else-if="editMode === 'replace'" type="button" class="primary-button"
                :disabled="busy || !sessionChanged" @click="replaceSessionBlock">{{ t('Replace entire Block') }}</button>
              <button v-else type="button" class="primary-button" :disabled="busy" @click="appendSession">{{ t('Append to {block}', { block: BLOCK }) }}</button>
            </div>
          </div>
          <div v-if="editMode === 'single'" class="advanced-actions">
            <button type="button" class="secondary-button" :disabled="busy" @click="toggleRawMode">{{ rawMode ? t('Edit text') : t('Edit JSON') }}</button>
          </div>
          <p v-else-if="editMode === 'replace'" class="advanced-hint advanced-warning">
            {{ t('This is the full live block, not the expression result. Saving overwrites all messages, including any received since you opened this editor.') }}
          </p>
          <p v-else class="advanced-hint">
            {{ t('Adds one message to the end of {block}. The selected message is not changed. This does not send a chat request or start a turn.', { block: BLOCK }) }}
          </p>
          <textarea v-if="!rawMode" v-model="draftContent" class="field-input" :readonly="busy" :aria-label="t('Message content')" />
          <textarea v-else v-model="sessionDraft" class="field-input schema-json advanced-session-json"
            :readonly="busy" spellcheck="false" :aria-label="editMode === 'replace' ? t('Whole block messages JSON') : editMode === 'single' ? t('Selected message JSON') : t('Message to append JSON')" />
          <p class="advanced-hint">{{ t('Standard messages forbid') }} <code>sequence</code>{{ t('. Changes affect future model input.') }}</p>
          <p v-if="sessionNotice" role="alert" class="advanced-error">{{ sessionNotice }}</p>
        </div>
        <template v-else>
        <form class="context-query" @submit.prevent="loadSession()">
          <label for="context-expression">{{ t('Message expression') }}</label>
          <input id="context-expression" v-model="sessionExpression" class="field-input"
            spellcheck="false" placeholder="recent[len-10:len]" :aria-label="t('Message expression')" />
          <button type="submit" class="secondary-button" :disabled="sessionLoading || busy || !sessionExpression.trim()">
            {{ sessionLoading ? t('Loading') : sessionExpression.trim() === BLOCK ? t('Reload') : t('Evaluate') }}
          </button>
        </form>
        <details class="session-raw context-request">
          <summary>{{ t('Preview request · read only') }}</summary>
          <pre class="init-preview">{{ sessionExpressionPreview }}</pre>
        </details>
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
              @click="sessionIndex = index"
            >
              <strong>#{{ index }} · {{ message.type }}</strong>
              <span v-if="'content' in message && message.content">
                {{ message.content.length <= 80 ? message.content : t('{count} characters', { count: message.content.length }) }}
              </span>
            </button>
            <p v-if="!sessionMessages.length" class="advanced-empty">
              {{ sessionLoading ? t('Loading') : sessionLoaded ? t('Expression returned no messages.') : t('No results loaded.') }}
            </p>
          </aside>
          <div class="advanced-editor">
            <div v-if="sessionLoaded" class="advanced-section-heading context-result">
              <div>
                <strong>{{ canEditRow ? t('Message #{index}', { index: sessionIndex ?? '–' }) : t('Read-only result') }} · {{ t('{count} total', { count: sessionMessages.length }) }}</strong>
                <span>{{ resultExpression }}</span>
              </div>
              <div v-if="sessionPreview" class="advanced-actions">
                <template v-if="canEditRow">
                  <button type="button" class="secondary-button" :disabled="busy || sessionLoading"
                    @click="startEdit('single', writableCopy(sessionPreview))">{{ t('Edit') }}</button>
                  <button type="button" class="secondary-button advanced-danger" :disabled="busy || sessionLoading"
                    @click="changeSelected(true)">{{ t('Delete') }}</button>
                </template>
                <button type="button" class="secondary-button" :disabled="busy || sessionLoading"
                  @click="startEdit('copy', writableCopy(sessionPreview))">{{ t('Append a copy') }}</button>
              </div>
            </div>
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
            </div>
            <details v-if="sessionPreview" class="session-raw" :open="!('content' in sessionPreview && sessionPreview.content) && !('reasoning' in sessionPreview && sessionPreview.reasoning)">
              <summary>{{ t('Raw JSON · read only') }}</summary>
              <pre class="session-preview-text">{{ JSON.stringify(sessionPreview, null, 2) }}</pre>
            </details>
          </div>
        </div>
        <div class="advanced-section-heading context-actions">
          <div>
            <strong>{{ BLOCK }}</strong>
            <span>{{ t('Live Block · Full edits use the read revision.') }}</span>
          </div>
          <div class="advanced-actions">
            <button type="button" class="secondary-button" :disabled="busy || sessionLoading"
              @click="startEdit('new', { type: 'user', content: '' })">{{ t('New message') }}</button>
            <button type="button" class="secondary-button" :disabled="busy || sessionLoading"
              @click="loadBlockDraft">{{ t('Edit full {block}', { block: BLOCK }) }}</button>
            <button type="button" class="secondary-button advanced-danger" :disabled="busy || sessionLoading"
              @click="clearSessionBlock">{{ t('Clear {block}', { block: BLOCK }) }}</button>
          </div>
        </div>
        </template>
      </div>
      <div v-else-if="tab === 'snapshots'" class="advanced-session">
        <SnapshotToolbar
          v-model="snapshotName"
          :busy="busy"
          :loading="snapshotLoading"
          @refresh="switchTab('snapshots')"
          @create="snapshotSession"
        />
        <p v-if="snapshotNotice" role="status" class="advanced-notice">{{ snapshotNotice }}</p>
        <p v-if="timeline" class="advanced-hint">
          {{ t('timeline: {file} · upstream {id}', { file: readableField(timeline, 'file_name'), id: readableField(timeline, 'upstream_id') }) }}
        </p>
        <div v-if="snapshots.length" class="advanced-custom-list">
          <article
            v-for="(snapshot, index) in snapshots"
            :key="index"
            class="advanced-custom-row"
          >
            <div class="advanced-custom-head">
              <strong>
                {{ t('Snapshot {id}', { id: readableField(snapshot, 'snapshot_id') }) }}
              </strong>
              <button
                type="button"
                class="secondary-button"
                :disabled="busy"
                @click="restoreSnapshot(snapshot)"
              >
                {{ t('Restore') }}
              </button>
            </div>
            <p class="advanced-hint">
              {{ t('file: {file} · upstream: {id}', { file: readableField(snapshot, 'file_name'), id: readableField(snapshot, 'upstream_id') }) }}
            </p>
          </article>
        </div>
        <p v-else class="advanced-empty">{{ t('No snapshots for this Agent.') }}</p>
      </div>

      <div v-else class="advanced-init agent-config">
        <div class="advanced-section-heading">
          <div>
            <strong>{{ t('Effective configuration') }} {{ dirty ? t('· Unsaved') : '' }}</strong>
            <span>{{ selectedAgent }} · {{ t('{count} lines', { count: lineCount }) }}</span>
          </div>
          <div class="advanced-actions">
            <button type="button" class="secondary-button" :disabled="configBusy" @click="readConfig">{{ t('Reload') }}</button>
            <button type="button" class="primary-button"
              :disabled="configBusy || !dirty || conflict || !checkConfigTarget || !selectedAgentReady"
              @click="saveConfig">{{ t('Save configuration') }}</button>
          </div>
        </div>
        <p class="advanced-hint">{{ t('This TOML combines Driver defaults and Agent overrides. Only changed values are saved, not comments or formatting. Saving does not restart the Driver.') }}</p>
        <div v-if="config" class="config-source">
          <div class="config-gutter" aria-hidden="true">
            <pre :style="{ transform: `translateY(-${scrollTop}px)` }">{{ lineNumbers }}</pre>
          </div>
          <textarea ref="editor" :aria-label="t('Agent configuration TOML')" :value="draft"
            :readonly="configBusy" wrap="off" spellcheck="false" autocapitalize="off" autocomplete="off"
            @input="editConfig" @scroll="scrollTop = editor?.scrollTop ?? 0" />
        </div>
        <p v-if="configError" class="advanced-error" role="alert">{{ configError }}</p>
        <p v-if="configStatus" class="advanced-notice" role="status">{{ configStatus }}</p>
        <details v-if="latestConfig" class="session-raw">
          <summary>{{ t('Latest server configuration · read only') }}</summary>
          <pre class="session-preview-text">{{ latestConfig.content }}</pre>
        </details>
      </div>
    </section>
    <ConfirmDialog :request="confirmRequest" @accept="confirmAccept" @dismiss="confirmDismiss" />
  </div>
</template>

<style scoped>
.context-query {
  display: grid;
  grid-template-columns: minmax(0, 1fr) auto;
  align-items: center;
  gap: 9px 12px;
}
.context-query label {
  grid-column: 1 / -1;
  color: var(--mg-text-secondary);
  font-size: 12px;
  font-weight: 550;
}
.context-query input {
  min-height: 36px;
  border-radius: 9px;
  font: 12px/18px var(--mg-font-mono);
}
.context-request .init-preview { margin: 0; }
.context-result, .context-actions { flex-wrap: wrap; }
.context-result > div { min-width: 0; overflow-wrap: anywhere; }
.context-result button { flex: none; }
.context-edit {
  display: flex;
  flex: 1 0 320px;
  flex-direction: column;
  gap: 12px;
}
.context-edit textarea {
  flex: 1;
  min-height: 180px;
  resize: none;
  border-radius: 10px;
  font: 12px/20px var(--mg-font-mono);
}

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
