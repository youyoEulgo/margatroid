<script setup lang="ts">
import {
  computed,
  nextTick,
  onBeforeUnmount,
  onMounted,
  ref,
  watch,
} from "vue";

interface DriverBootstrap {
  endpoint: string;
  address: string;
}
const driverBoot: DriverBootstrap | undefined = (
  window as unknown as { __MARGATROID_DRIVER__?: DriverBootstrap }
).__MARGATROID_DRIVER__;
const driverMode = !!driverBoot;
import { storeToRefs } from "pinia";
import {
  Activity,
  Archive,
  ChevronDown,
  ChevronRight,
  CloudOff,
  Command,
  ImagePlus,
  Menu,
  MessageSquare,
  PanelRight,
  Plus,
  Send,
  Square,
  Settings2,
  SlidersHorizontal,
  UserRound,
  UsersRound,
  Wifi,
  X,
} from "lucide-vue-next";

import {
  useWorkbenchStore,
  resourceName,
  workspaceKey,
  type ConversationEntry,
} from "@/stores/workbench";
import SidebarTree from "@/components/SidebarTree.vue";
import TranscriptRow from "@/components/TranscriptRow.vue";
import TranscriptGroup from "@/components/TranscriptGroup.vue";
import ModelConfigPanel from "@/components/ModelConfigPanel.vue";
import { useTranscript } from "@/lib/transcript";
import { buildConversationMessages, buildTranscriptNodes } from "@/lib/conversationDisplay";
import { formatRecordTime } from "@/lib/time";
import { conversationStatus, driverStateLabel } from "@/lib/driverState";
import {
  IMAGE_ACCEPT,
  importImage,
  validateImageBudget,
  wireImages,
  metadataText,
  type DraftImage,
} from "@/lib/images";

const store = useWorkbenchStore();
const {
  endpoint,
  tokenUsage,
  contextTokens,
  contextWindowTokens,
  connectionStatus,
  stateReady,
  connectionError,
  workspaces,
  selectedDefinition,
  selectedRuntimeWorkspace,
  workspaceOperationPending,
  workspaceNotice,
  selectedWorkspace,
  selectedAgent,
  selectedAgentName,
  selectedAgentState,
  selectedAgentReady,
  selectedAgentIdle,
  abortPending,
  selectedAgentWorking,
  selectedDriverState,
  selectedDriverErrors,
  sidebarTree,
  toolOptions,
  sandboxOptions,
  visibleMessages,
  memoryHasOlder,
  selectedMemoryError,
  selectedMclEntries,
  selectedSessionLogs,
  agentLogHistoryLoaded,
  modelOptions,
  lastFailures,
} = storeToRefs(store);
const canAbortTurn = computed(() => store.canAbortTurn);
const processPlaceholder = computed(() =>
  conversationStatus(
    selectedDriverState.value,
    selectedAgentWorking.value,
    visibleMessages.value.at(-1),
  ),
);
const conversationMessages = computed(() =>
  buildConversationMessages(
    visibleMessages.value.filter((message) => !isMcLRecord(message)),
  ),
);
const conversationNodes = computed(() =>
  buildTranscriptNodes(conversationMessages.value),
);

const draft = ref("");
const draftImages = ref<DraftImage[]>([]);
const imagePicker = ref<HTMLInputElement | null>(null);
const uploadMenuOpen = ref(false);
const composerError = ref("");
const importingImages = ref(false);
const dragActive = ref(false);
const compacting = ref(false);
const compactNotice = ref("");
let draftGeneration = 0;
let pickerGeneration = 0;
function openImagePicker() {
  uploadMenuOpen.value = false;
  pickerGeneration = draftGeneration;
  imagePicker.value?.click();
}
const composerRoute = computed(
  () =>
    `${endpoint.value}:${selectedWorkspace.value?.path}:${selectedAgent.value}`,
);
watch(
  composerRoute,
  () => {
    draftGeneration++;
    draft.value = "";
    draftImages.value = [];
    composerError.value = "";
    compactNotice.value = "";
    importingImages.value = false;
    submittingMessage.value = false;
    uploadMenuOpen.value = false;
    modelMenuOpen.value = false;
    if (imagePicker.value) imagePicker.value.value = "";
  },
  { flush: "sync" },
);
const canEditComposer = computed(
  () =>
    !!selectedWorkspace.value &&
    connectionStatus.value === "online" &&
    stateReady.value &&
    selectedAgentIdle.value &&
    !submittingMessage.value &&
    !compacting.value,
);
async function importFiles(files: File[]) {
  if (!canEditComposer.value || importingImages.value || !files.length) return;
  const generation = draftGeneration;
  importingImages.value = true;
  composerError.value = "";
  try {
    validateImageBudget([
      ...draftImages.value.map((image) => image.size),
      ...files.map((file) => file.size),
    ]);
    const imported: DraftImage[] = [];
    for (const file of files) imported.push(await importImage(file));
    if (generation === draftGeneration) draftImages.value.push(...imported);
  } catch (error) {
    if (generation === draftGeneration)
      composerError.value =
        error instanceof Error ? error.message : "Image import failed";
  } finally {
    if (generation === draftGeneration) importingImages.value = false;
  }
}
function pickImages(event: Event) {
  const input = event.target as HTMLInputElement;
  if (pickerGeneration === draftGeneration)
    void importFiles(Array.from(input.files ?? []));
  input.value = "";
}
function dragHasFiles(event: DragEvent): boolean {
  return Array.from(event.dataTransfer?.types ?? []).includes("Files");
}

function dragEnter(event: DragEvent) {
  if (!dragHasFiles(event) || !canEditComposer.value) return;
  event.preventDefault();
  dragActive.value = true;
}

function dragOver(event: DragEvent) {
  if (!dragHasFiles(event)) return;
  event.preventDefault();
  if (event.dataTransfer) event.dataTransfer.dropEffect = "copy";
}

function dragLeave(event: DragEvent) {
  if (!dragHasFiles(event)) return;
  const related = event.relatedTarget as Node | null;
  if (related && (event.currentTarget as Node | null)?.contains(related))
    return;
  dragActive.value = false;
}

function dropFiles(event: DragEvent) {
  dragActive.value = false;
  if (!canEditComposer.value) return;
  const files = Array.from(event.dataTransfer?.files ?? []).filter((file) =>
    file.type.startsWith("image/"),
  );
  if (files.length) void importFiles(files);
}

function pasteImages(event: ClipboardEvent) {
  const files = Array.from(event.clipboardData?.items ?? [])
    .filter((item) => item.kind === "file" && item.type.startsWith("image/"))
    .map((item) => item.getAsFile())
    .filter((file): file is File => file !== null);
  if (!files.length) return;
  event.preventDefault();
  void importFiles(files);
}

const submittingMessage = ref(false);
const draftInput = ref<HTMLTextAreaElement | null>(null);
const messageList = ref<HTMLElement | null>(null);
const conversationPane = ref<HTMLElement | null>(null);
const composerFooter = ref<HTMLElement | null>(null);
let composerObserver: ResizeObserver | undefined;
const toolManager = ref<HTMLElement | null>(null);
const uploadControl = ref<HTMLElement | null>(null);
const modelControl = ref<HTMLElement | null>(null);
const modelMenuOpen = ref(false);
const toolsOpen = ref(false);
const advancedOpen = ref(false);
const sidebarOpen = ref(false);
const activityOpen = ref(false);
const activityTab = ref<"activity" | "mcl">("activity");
const settingsOpen = ref(false);
const settingsTab = ref<"connection" | "models">("connection");
const logFilter = ref<"all" | "errors">("all");
const endpointDraft = ref(endpoint.value);
const formError = ref("");
const activityLogs = computed(() => selectedSessionLogs.value);
const displayedLogs = computed(() => {
  if (logFilter.value === "errors") {
    return activityLogs.value.filter(
      (entry) => entry.level === "ERROR" || entry.level === "WARN",
    );
  }
  return activityLogs.value;
});

const selectedAgentFailure = computed(() => {
  const workspace = selectedWorkspace.value;
  const agent = selectedAgent.value;
  if (!workspace || !agent) return null;
  return lastFailures.value.get(`${workspaceKey(workspace)}:${agent}`) ?? null;
});

const connectionLabel = computed(() => {
  if (connectionStatus.value === "online") return "Connected";
  if (connectionStatus.value === "connecting") return "Connecting";
  return "Offline";
});

function compactTokenNumber(value: number) {
  const units = [
    { threshold: 1_000_000_000_000, suffix: "t" },
    { threshold: 1_000_000_000, suffix: "b" },
    { threshold: 1_000_000, suffix: "m" },
    { threshold: 1_000, suffix: "k" },
  ];
  const unit = units.find(({ threshold }) => value >= threshold);
  if (!unit) return String(value);
  const scaled = value / unit.threshold;
  const formatted =
    scaled >= 100 ? scaled.toFixed(0) : scaled.toFixed(1).replace(/\.0$/, "");
  return `${formatted}${unit.suffix}`;
}

const tokenUsageItems = computed(() => {
  const input = tokenUsage.value.input;
  const output = tokenUsage.value.output;
  const cached = tokenUsage.value.cached;
  const hitRate = input > 0 ? cached / input : 0;
  return [
    {
      label: "In",
      value: compactTokenNumber(input),
      title: `Input tokens: ${input.toLocaleString()}`,
    },
    {
      label: "Out",
      value: compactTokenNumber(output),
      title: `Output tokens: ${output.toLocaleString()}`,
    },
    {
      label: "Cached",
      value: compactTokenNumber(cached),
      title: `Cache-hit tokens: ${cached.toLocaleString()}`,
    },
    {
      label: "Hit",
      value: `${(hitRate * 100).toFixed(1)}%`,
      title: `Cache hit rate: ${(hitRate * 100).toFixed(2)}%`,
    },
  ];
});

const selectedModel = computed(() => selectedAgentState.value?.model ?? null);
const modelChoices = computed(() => {
  const ids = modelOptions.value.map((route) => route.id);
  if (selectedModel.value && !ids.includes(selectedModel.value.id))
    ids.unshift(selectedModel.value.id);
  return ids;
});
const modelSwitching = ref(false);
const modelTitle = computed(() => {
  const model = selectedModel.value;
  if (!model) return "";
  const details = [
    `${model.id} · ${model.provider}/${model.api_type}`,
    `Context window: ${model.context_window_tokens.toLocaleString()} tokens`,
    model.thinking ? `Thinking: ${model.thinking}` : "",
    model.reasoning_effort ? `Reasoning effort: ${model.reasoning_effort}` : "",
  ].filter(Boolean);
  return details.join("\n");
});

async function chooseModel(id: string) {
  modelMenuOpen.value = false;
  if (!id || id === selectedModel.value?.id || modelSwitching.value) return;
  if (!canEditComposer.value) return;
  modelSwitching.value = true;
  composerError.value = "";
  try {
    await store.selectModel(id);
  } catch (error) {
    composerError.value =
      error instanceof Error ? error.message : "Model change failed";
  } finally {
    modelSwitching.value = false;
  }
}

const contextWindowUsage = computed(() => {
  const used = contextTokens.value;
  const maximum = contextWindowTokens.value;
  const known =
    used !== null &&
    Number.isFinite(used) &&
    used >= 0 &&
    maximum !== null &&
    Number.isFinite(maximum) &&
    maximum > 0;
  const ratio = known ? used / maximum : 0;
  return {
    ratio,
    dashOffset: 44 * (1 - Math.min(ratio, 1)),
    label: known ? `${(ratio * 100).toFixed(1)}%` : "—",
    title: known
      ? `Context window: ${used.toLocaleString()} / ${maximum.toLocaleString()} tokens (${(ratio * 100).toFixed(1)}%). Based on the latest assistant usage.`
      : "Context window usage unavailable",
  };
});

const currentChannelLabel = computed(() => {
  const workspace = selectedWorkspace.value;
  if (!workspace) return "Select a workspace";
  if (selectedAgent.value) return selectedAgentName.value;
  return selectedDefinition.value?.cache.agents.length
    ? "Choose an agent"
    : "No members configured";
});

const { onMessageScroll, onMessageWheel, resumeMessages, vMessageIn } =
  useTranscript(
    messageList,
    composerRoute,
    () =>
      processPlaceholder.value +
      selectedDriverErrors.value.map((notice) => `${notice.id}:${notice.message}`).join("") +
      visibleMessages.value.map(
        (message) =>
          `${message.key}:${message.thinking.length}:${message.content.length}:${message.toolCalls.length}:${message.toolResults?.size ?? 0}`,
      ).join("\n"),
    () => {
      if (memoryHasOlder.value && !store.selectedMemoryView?.loading)
        store.loadOlderHistory();
    },
  );

const MAX_DRAFT_HEIGHT = 168;

function autosizeDraft() {
  const input = draftInput.value;
  if (!input) return;
  input.style.height = "auto";
  input.style.height = `${Math.min(input.scrollHeight, MAX_DRAFT_HEIGHT)}px`;
}

watch(draft, () => nextTick(autosizeDraft));

function logLevelClass(log: { level: string }) {
  return `log-level--${log.level.toLowerCase()}`;
}

function closeFloatingOnOutsideClick(event: MouseEvent) {
  const target = event.target;
  if (!(target instanceof Node)) return;
  if (
    toolsOpen.value &&
    toolManager.value &&
    !toolManager.value.contains(target)
  )
    toolsOpen.value = false;
  if (
    uploadMenuOpen.value &&
    uploadControl.value &&
    !uploadControl.value.contains(target)
  )
    uploadMenuOpen.value = false;
  if (
    modelMenuOpen.value &&
    modelControl.value &&
    !modelControl.value.contains(target)
  )
    modelMenuOpen.value = false;
}

function closeOverlaysOnEscape(event: KeyboardEvent) {
  if (event.key !== "Escape") return;
  settingsOpen.value = false;
  activityOpen.value = false;
  advancedOpen.value = false;
  modelMenuOpen.value = false;
  toolsOpen.value = false;
  uploadMenuOpen.value = false;
  sidebarOpen.value = false;
}

let driverSelectionWatch: (() => void) | undefined;
function selectDriverAgent() {
  if (!driverBoot) return;
  const workspace = store.sidebarTree.workspaces.find((entry) =>
    entry.agents.some((agent) => agent.id === driverBoot.address),
  );
  if (!workspace) return;
  if (
    store.selectedAgent !== driverBoot.address ||
    store.selectedWorkspaceKey !== workspace.path
  )
    store.selectAgent(driverBoot.address, workspace.path);
}
onMounted(() => {
  if (driverBoot) {
    store.endpoint = driverBoot.endpoint;
    endpointDraft.value = driverBoot.endpoint;
    driverSelectionWatch = watch(() => store.sidebarTree, selectDriverAgent, {
      deep: true,
      immediate: true,
    });
  } else if (!selectedWorkspace.value && workspaces.value[0]) {
    store.selectWorkspace(workspaces.value[0].path);
  }
  store.connect();
  document.addEventListener("click", closeFloatingOnOutsideClick);
  document.addEventListener("keydown", closeOverlaysOnEscape);

  composerObserver = new ResizeObserver(() => {
    const pane = conversationPane.value;
    const footer = composerFooter.value;
    if (!pane || !footer) return;
    pane.style.setProperty("--mg-composer-height", `${footer.offsetHeight}px`);
  });
  if (composerFooter.value) composerObserver.observe(composerFooter.value);
});

onBeforeUnmount(() => {
  driverSelectionWatch?.();
  document.removeEventListener("click", closeFloatingOnOutsideClick);
  document.removeEventListener("keydown", closeOverlaysOnEscape);
  clearTimeout(copiedTimer);
  composerObserver?.disconnect();
  store.disconnect();
});

async function runAgentAction(action: () => Promise<unknown>) {
  try {
    await action();
  } catch (error) {
    if (connectionStatus.value === "online")
      composerError.value =
        error instanceof Error ? error.message : "Action failed";
  }
}

async function runWorkspaceAction(action: () => Promise<unknown>) {
  try {
    await action();
    workspaceNotice.value = "";
  } catch (error) {
    workspaceNotice.value =
      error instanceof Error ? error.message : "Workspace operation failed";
  }
}

function abortTurn() {
  void runAgentAction(() => store.abortTurn());
}

function selectWorkspace(key: string) {
  store.selectWorkspace(key);
  sidebarOpen.value = false;
  resumeMessages();
}

function selectMember(agent: string | null, key?: string) {
  store.selectAgent(agent, key);
  sidebarOpen.value = false;
  resumeMessages();
}

function openAdvanced() {
  advancedOpen.value = true;
}

function openSettings() {
  settingsTab.value = "connection";
  endpointDraft.value = endpoint.value;
  formError.value = "";
  settingsOpen.value = true;
}

function saveSettings() {
  try {
    if (store.connect(endpointDraft.value)) settingsOpen.value = false;
    else formError.value = "Check the WebSocket endpoint";
  } catch {
    formError.value = "Check the WebSocket endpoint";
  }
}

/** Let the wheel roll through the composer into the message list. */
function handleComposerWheel(event: WheelEvent) {
  const list = messageList.value;
  if (!list) return;

  const target = event.target;
  if (target instanceof Element) {
    // Keep native scrolling inside the expanded tool manager panel.
    if (target.closest(".tool-manager-panel, .image-row")) return;
    // Keep native scrolling inside an overflowing textarea draft.
    if (
      target instanceof HTMLTextAreaElement &&
      target.scrollHeight > target.clientHeight
    ) {
      return;
    }
  }

  event.preventDefault();
  onMessageWheel(event);
  list.scrollTop += event.deltaY;
}

function formatTime(timestamp: number) {
  return formatRecordTime(timestamp);
}

function formatLogTime(timestamp: number) {
  return formatRecordTime(timestamp, true);
}

const copiedKey = ref("");
let copiedTimer: ReturnType<typeof setTimeout> | undefined;

async function copyText(value: string): Promise<boolean> {
  try {
    await navigator.clipboard.writeText(value);
    return true;
  } catch {
    // Clipboard API needs a secure context; keep a legacy fallback.
    const area = document.createElement("textarea");
    area.value = value;
    area.setAttribute("readonly", "");
    area.style.position = "fixed";
    area.style.opacity = "0";
    document.body.appendChild(area);
    area.select();
    const copied = document.execCommand("copy");
    area.remove();
    return copied;
  }
}

async function copyMessage(message: ConversationEntry) {
  if (!message.content) return;
  if (!(await copyText(message.content))) {
    composerError.value = "Could not copy the message";
    return;
  }
  copiedKey.value = message.key;
  clearTimeout(copiedTimer);
  copiedTimer = setTimeout(() => {
    if (copiedKey.value === message.key) copiedKey.value = "";
  }, 1200);
}

function isMcLRecord(message: ConversationEntry) {
  return message.role === "record" && message.kind === "mcl";
}

const mclRecords = computed(() => selectedMclEntries.value);

</script>

<template>
  <div :class="['app-shell', { 'driver-mode': driverMode }]">
    <div
      v-if="sidebarOpen"
      class="mobile-scrim"
      @click="sidebarOpen = false"
    ></div>
    <aside
      :class="['workspace-sidebar', { 'workspace-sidebar--open': sidebarOpen }]"
    >
      <div class="brand-row">
        <div class="brand-mark">
          <Command :size="16" :stroke-width="2.4" />
        </div>
        <div class="brand-copy">
          <strong>margatroid</strong>
          <span>{{ connectionLabel }}</span>
        </div>
        <button
          class="icon-button sidebar-close"
          title="Close navigation"
          @click="sidebarOpen = false"
        >
          <X :size="17" />
        </button>
      </div>

      <button
        class="connection-strip"
        title="Open connection settings"
        @click="openSettings"
      >
        <span
          :class="['status-dot', `status-dot--${connectionStatus}`]"
          aria-hidden="true"
        ></span>
        <span class="connection-copy">
          <strong>{{ connectionLabel }}</strong>
          <small>{{ endpoint.replace(/^wss?:\/\//, "") }}</small>
        </span>
        <Settings2 :size="15" />
      </button>

      <div class="sidebar-heading"><span>Workspaces</span></div>

      <nav class="sidebar-scroll" aria-label="Workspaces">
        <SidebarTree
          :model="sidebarTree"
          :pending="workspaceOperationPending"
          :offline="connectionStatus !== 'online'"
          @select-workspace="selectWorkspace"
          @toggle-workspace="store.toggleWorkspace"
          @select-agent="selectMember"
        />
      </nav>

      <div v-if="workspaceNotice" class="sidebar-footnote" role="status">
        {{ workspaceNotice }}
      </div>
    </aside>

    <main ref="conversationPane" class="conversation-pane">
      <header class="conversation-header">
        <button
          class="icon-button mobile-menu"
          title="Open navigation"
          @click="sidebarOpen = true"
        >
          <Menu :size="19" />
        </button>
        <div class="conversation-heading">
          <div class="channel-avatar">
            <UserRound :size="17" />
          </div>
          <div>
            <div class="channel-title">{{ currentChannelLabel }}</div>
            <div class="channel-subtitle">
              <span v-if="selectedWorkspace">{{ selectedWorkspace.name }}</span>
              <span v-if="selectedWorkspace">·</span>
              <span>{{
                selectedAgentState?.status || connectionLabel.toLowerCase()
              }}</span>
            </div>
          </div>
        </div>
        <div class="header-actions">
          <button
            class="icon-button"
            :class="{ 'icon-button--active': activityOpen }"
            title="Toggle activity"
            @click="activityOpen = !activityOpen"
          >
            <PanelRight :size="18" />
          </button>
        </div>
      </header>

      <section
        ref="messageList"
        class="message-list"
        aria-live="polite"
        @scroll="onMessageScroll"
        @wheel="onMessageWheel"
      >
        <div class="transcript-content">
        <div v-if="!selectedWorkspace" class="empty-state">
          <div class="empty-icon">
            <UsersRound :size="23" />
          </div>
          <strong>Choose a workspace</strong>
        </div>
        <div
          v-else-if="!conversationNodes.length && !processPlaceholder && !selectedDriverErrors.length"
          class="empty-state empty-state--conversation"
        >
          <div class="empty-icon">
            <MessageSquare :size="22" />
          </div>
          <strong>{{ selectedAgentName }}</strong>
          <span v-if="selectedAgentState?.status === 'starting'"
            >Agent is starting.</span
          >
          <span v-else-if="!selectedRuntimeWorkspace"
            >Workspace is stopped. Start it to run its configured members.</span
          >
          <span v-else-if="!selectedDefinition?.cache.agents.length"
            >No members configured.</span
          >
          <span v-else-if="!selectedAgent"
            >Choose an agent in the sidebar.</span
          >
          <span v-else-if="!selectedAgentReady"
            >Agent is not running. Start the workspace or inspect runtime
            errors.</span
          >
          <span v-else>Conversation is ready.</span>
          <span v-if="selectedAgentFailure" class="agent-failure">
            Agent error
          </span>
        </div>

        <div
          v-if="conversationNodes.length || processPlaceholder || selectedDriverErrors.length"
          class="message-flow"
        >
          <template v-for="node in conversationNodes" :key="node.key">
            <TranscriptGroup
              v-if="node.kind === 'collapsed'"
              v-message-in
              :group="node.group"
              :endpoint="endpoint"
              :copied-key="copiedKey"
              @copy="copyMessage"
            />
            <TranscriptRow
              v-else
              v-message-in
              :row="node"
              :endpoint="endpoint"
              :copied-key="copiedKey"
              @copy="copyMessage"
            />
          </template>
          <article
            v-for="notice in selectedDriverErrors"
            :key="notice.id"
            v-message-in
            class="message-row message-row--error"
            role="alert"
          >
            <div class="message-body">
              <div class="message-content message-content--plain">{{ notice.message }}</div>
              <div class="message-meta">
                <button
                  type="button"
                  class="message-copy"
                  title="Dismiss error"
                  aria-label="Dismiss error"
                  @click="store.dismissDriverNotification(notice.id)"
                >
                  <span aria-hidden="true">×</span>
                </button>
              </div>
            </div>
          </article>
          <div
            v-if="processPlaceholder"
            :key="processPlaceholder"
            v-message-in
            class="message-row message-row--tag"
            role="status"
            :title="driverStateLabel(selectedDriverState)"
          >
            <div class="message-body message-disclosure message-tag-group">
              <span class="process-placeholder">{{ processPlaceholder }}</span>
            </div>
          </div>
        </div>

        <div v-if="selectedMemoryError" class="inline-error">
          <span>Context error · {{ selectedMemoryError }}</span>
        </div>
        <div v-if="connectionError" class="inline-error">
          <CloudOff :size="16" />
          <span>{{ connectionError }}</span>
          <button class="text-button" @click="openSettings">Configure</button>
        </div>
        </div>
      </section>
    </main>

    <aside v-if="activityOpen" class="activity-panel">
      <div class="activity-header">
        <div>
          <span class="eyebrow">Runtime</span>
          <h2>Activity</h2>
        </div>
        <button
          class="icon-button"
          title="Close panel"
          @click="activityOpen = false"
        >
          <X :size="17" />
        </button>
      </div>
      <div class="activity-tabs" role="tablist" aria-label="Audit panel">
        <button
          id="activity-tab"
          type="button"
          role="tab"
          :aria-selected="activityTab === 'activity'"
          aria-controls="activity-tabpanel"
          :class="{ active: activityTab === 'activity' }"
          @click="activityTab = 'activity'"
        >
          Activity
        </button>
        <button
          id="mcl-tab"
          type="button"
          role="tab"
          :aria-selected="activityTab === 'mcl'"
          aria-controls="mcl-tabpanel"
          :class="{ active: activityTab === 'mcl' }"
          @click="activityTab = 'mcl'"
        >
          Audit <span>{{ mclRecords.length }}</span>
        </button>
      </div>
      <div
        v-if="activityTab === 'mcl'"
        id="mcl-tabpanel"
        class="activity-list"
        role="tabpanel"
        aria-labelledby="mcl-tab"
      >
        <p v-if="!mclRecords.length" class="activity-empty">
          No operation audit records for the selected agent
        </p>
        <details
          v-for="record in mclRecords"
          :key="record.key"
          class="mcl-audit-entry"
        >
          <summary>
            #{{ record.sequence }} · {{ record.content || "operation" }} ·
            {{ formatTime(record.timestamp) }}
          </summary>
          <pre>{{ metadataText(record.payload) }}</pre>
        </details>
      </div>
      <div
        v-if="activityTab === 'activity'"
        class="activity-filter"
        role="group"
        aria-label="Filter activity"
      >
        <button
          type="button"
          :class="{ active: logFilter === 'all' }"
          @click="logFilter = 'all'"
        >
          All <span>{{ activityLogs.length }}</span>
        </button>
        <button
          type="button"
          :class="{ active: logFilter === 'errors' }"
          @click="logFilter = 'errors'"
        >
          Errors
          <span>{{
            activityLogs.filter(
              (log) => log.level === "ERROR" || log.level === "WARN",
            ).length
          }}</span>
        </button>
        <button
          v-if="!agentLogHistoryLoaded"
          type="button"
          class="activity-history"
          @click="store.loadLogHistory()"
        >
          Load history
        </button>
      </div>
      <div
        v-if="activityTab === 'activity'"
        id="activity-tabpanel"
        class="activity-list"
        role="tabpanel"
        aria-labelledby="activity-tab"
      >
        <div v-if="!displayedLogs.length" class="activity-empty">
          <Activity :size="18" />
          <span>No runtime events</span>
        </div>
        <div v-for="log in displayedLogs" :key="log.key" class="log-entry">
          <span :class="['log-level', logLevelClass(log)]">{{
            log.level
          }}</span>
          <div class="log-copy">
            <p>{{ log.message }}</p>
            <small>{{ log.target }} · {{ formatLogTime(log.timestamp) }}</small>
            <code v-for="field in log.fields" :key="field.name"
              >{{ field.name }}={{ field.value }}</code
            >
          </div>
        </div>
      </div>
      <button
        v-if="activityTab === 'activity'"
        class="activity-clear"
        type="button"
        @click="store.clearLogs"
      >
        Clear activity
      </button>
    </aside>

    <div
      v-if="settingsOpen"
      class="dialog-backdrop"
      @click.self="settingsOpen = false"
    >
      <section
        class="dialog"
        :class="{ 'model-dialog': settingsTab === 'models' }"
        role="dialog"
        aria-modal="true"
        aria-labelledby="settings-title"
      >
        <div class="dialog-header">
          <div>
            <span class="eyebrow">Daemon</span>
            <h2 id="settings-title">Settings</h2>
          </div>
          <button
            class="icon-button"
            title="Close"
            @click="settingsOpen = false"
          >
            <X :size="17" />
          </button>
        </div>
        <div
          class="settings-tabs"
          role="tablist"
          aria-label="Settings sections"
        >
          <button
            type="button"
            :class="{ active: settingsTab === 'connection' }"
            :aria-selected="settingsTab === 'connection'"
            @click="settingsTab = 'connection'"
          >
            Connection
          </button>
          <button
            type="button"
            :class="{ active: settingsTab === 'models' }"
            :aria-selected="settingsTab === 'models'"
            @click="settingsTab = 'models'"
          >
            Models
          </button>
        </div>
        <template v-if="settingsTab === 'connection'">
          <label class="field-label" for="endpoint">WebSocket endpoint</label>
          <input
            id="endpoint"
            v-model="endpointDraft"
            class="field-input"
            placeholder="ws://127.0.0.1:3939/ws"
            @keydown.enter="saveSettings"
          />
          <p v-if="formError" class="form-error">{{ formError }}</p>
          <div class="dialog-actions">
            <button class="secondary-button" @click="settingsOpen = false">
              Cancel
            </button>
            <button class="primary-button" @click="saveSettings">
              <Wifi :size="16" /> Connect
            </button>
          </div>
        </template>
        <ModelConfigPanel v-show="settingsTab === 'models'" />
      </section>
    </div>
  </div>
</template>
