<script setup lang="ts">
import { computed, nextTick, onMounted, ref, watch } from 'vue';
import { t } from '@/i18n';
import { storeToRefs } from 'pinia';
import { Activity, Boxes, ChevronRight, Cpu, History, ShieldCheck, Wrench } from 'lucide-vue-next';
import { useWorkbenchStore } from '@/stores/workbench';
import { isRecord } from '@/types/protocol';
import { formatRecordTime } from '@/lib/time';
import { cacheHitRate, formatTokenCount } from '@/lib/usage';
import { driverStateLabel } from '@/lib/driverState';

const store = useWorkbenchStore();
const {
  selectedAgent,
  selectedAgentState,
  selectedAgentName,
  selectedWorkspace,
  visibleMessages,
  memoryHasOlder,
  selectedMemoryError,
  toolDefinitions,
  taskStates,
  wrapperOptions,
  selectedAgentUsage,
  selectedAgentUsageError,
  selectedDriverErrors,
} = storeToRefs(store);

const historyList = ref<HTMLElement | null>(null);
const olderPending = ref(false);
let olderAnchor: { height: number; top: number } | null = null;
let olderTimer: ReturnType<typeof setTimeout> | undefined;

const address = computed(() => selectedAgent.value ?? '');
const agent = computed(() => selectedAgentState.value);
const model = computed(() => agent.value?.model ?? null);
const usage = computed(() => selectedAgentUsage.value?.usage ?? null);
const usageRevision = computed(() =>
  selectedAgentUsage.value ? selectedAgentUsage.value.revision.toLocaleString() : '',
);
const usageHitRate = computed(() =>
  usage.value
    ? cacheHitRate(usage.value.cache_hit_tokens, usage.value.cache_reported_input_tokens)
    : null,
);
const tools = computed(() => toolDefinitions.value.get(address.value) ?? []);
const tasks = computed(() => taskStates.value.get(address.value) ?? []);
interface InfoHistoryRow {
  key: string;
  sequence: number | null;
  turn: string | null;
  kind: string;
  content: string;
  payload: unknown;
  created_at_ms: number;
}

const history = computed<InfoHistoryRow[]>(() =>
  visibleMessages.value.map((entry) => ({
    key: entry.key,
    sequence: entry.sequence,
    turn: null,
    kind: entry.kind,
    content: entry.content,
    payload: entry.payload ?? { type: entry.messageType ?? entry.role, content: entry.content },
    created_at_ms: entry.timestamp,
  })),
);
const hasOlder = computed(() => memoryHasOlder.value);
const wrapperActive = computed(() => agent.value?.wrapper ?? null);
const driverStateText = computed(() => driverStateLabel(agent.value?.driver_state));

function payloadOf(message: InfoHistoryRow): Record<string, unknown> {
  return isRecord(message.payload) ? message.payload : {};
}

function messageType(message: InfoHistoryRow): string {
  const type = payloadOf(message).type;
  return typeof type === 'string' ? type : t('message');
}

function historyPreview(message: InfoHistoryRow): string {
  const payload = payloadOf(message);
  if (Array.isArray(payload.tool_calls) && payload.tool_calls.length) {
    const names = payload.tool_calls
      .map((call) =>
        isRecord(call) && typeof call.tool_name === 'string' ? call.tool_name : t('tool'),
      )
      .join(', ');
    return t('tool calls: {names}', { names });
  }
  if (typeof payload.tool_name === 'string') {
    const content = typeof payload.content === 'string' ? payload.content : '';
    return `${payload.tool_name}${content ? ` · ${content.slice(0, 80)}` : ''}`;
  }
  if (typeof payload.content === 'string' && payload.content.trim())
    return payload.content.replace(/\s+/g, ' ');
  if (typeof payload.reasoning === 'string' && payload.reasoning.trim())
    return payload.reasoning.replace(/\s+/g, ' ');
  if (typeof payload.message === 'string') return payload.message;
  return message.content || t('(empty)');
}

function historyDetail(message: InfoHistoryRow): string {
  return JSON.stringify(message.payload, null, 2) ?? String(message.content);
}

function outputText(output: unknown[]): string {
  return output
    .map((value) => (typeof value === 'string' ? value : JSON.stringify(value, null, 2)))
    .join('\n');
}

function scrollHistoryBottom() {
  const list = historyList.value;
  if (list) list.scrollTop = list.scrollHeight;
}

function loadOlder() {
  const list = historyList.value;
  if (!list || olderPending.value || !hasOlder.value) return;
  olderAnchor = { height: list.scrollHeight, top: list.scrollTop };
  olderPending.value = true;
  store.loadOlderHistory();
  clearTimeout(olderTimer);
  olderTimer = setTimeout(() => {
    olderPending.value = false;
    olderAnchor = null;
  }, 1500);
}

function onHistoryScroll() {
  const list = historyList.value;
  if (!list || olderPending.value || list.scrollTop > 64) return;
  loadOlder();
}

watch(
  () => history.value.length,
  async (next, previous) => {
    if (!olderAnchor || next <= previous) return;
    await nextTick();
    const list = historyList.value;
    if (list) list.scrollTop = list.scrollHeight - olderAnchor.height + olderAnchor.top;
    olderPending.value = false;
    olderAnchor = null;
    clearTimeout(olderTimer);
  },
);

watch(
  () => history.value.length,
  async (next, previous) => {
    if (olderAnchor || next <= previous) return;
    await nextTick();
    scrollHistoryBottom();
  },
);

watch(selectedAgent, async () => {
  await nextTick();
  scrollHistoryBottom();
});

onMounted(async () => {
  await nextTick();
  scrollHistoryBottom();
});
</script>

<template>
  <div class="info-panel">
    <div v-if="!selectedAgent" class="shell-empty">
      <div class="empty-icon"><Boxes :size="22" /></div>
      <strong>{{ t('No agent selected') }}</strong>
      <span>{{ t('Select an Agent to inspect its resources.') }}</span>
    </div>
    <template v-else>
      <div class="info-scroll">
      <section class="info-hero">
        <div>
          <span class="eyebrow">{{ t('Agent') }}</span>
          <h2>{{ selectedAgentName }}</h2>
          <code>{{ selectedAgent }}</code>
        </div>
        <span class="info-status">{{ t(agent?.status ?? 'unknown') }}</span>
      </section>

      <p
        v-for="notice in selectedDriverErrors"
        :key="notice.id"
        class="info-error info-agent-error"
        role="alert"
      >
        {{ notice.message }}
        <button
          type="button"
          class="text-button"
          :aria-label="t('Dismiss error')"
          @click="store.dismissDriverNotification(notice.id)"
        >
          {{ t('Dismiss') }}
        </button>
      </p>

      <p v-if="agent?.error" class="info-error info-agent-error">
        {{ t('Agent error') }} · {{ agent.error.code }}
      </p>

      <section class="info-grid">
        <div>
          <span>{{ t('Workspace') }}</span
          ><code>{{ selectedWorkspace?.name ?? agent?.workspace.id ?? '—' }}</code>
        </div>
        <div>
          <span>{{ t('Turn') }}</span><code>{{ agent?.turn ?? t('idle') }}</code>
        </div>
        <div>
          <span>{{ t('Wrapper') }}</span><code>{{ wrapperActive ?? t('none') }}</code>
        </div>
        <div>
          <span>{{ t('Driver state') }}</span><code>{{ driverStateText || t('idle') }}</code>
        </div>
        <div>
          <span>{{ t('Context') }}</span
          ><code>{{ model ? t('{count} tokens', { count: model.context_window_tokens.toLocaleString() }) : '—' }}</code>
        </div>
      </section>

      <section class="info-section">
        <h3><Cpu :size="14" /> {{ t('Model') }}</h3>
        <div v-if="model" class="info-model">
          <div>
            <span>{{ t('Model') }}</span><code>{{ model.id }}</code>
          </div>
          <div>
            <span>{{ t('Provider / API') }}</span><code>{{ model.provider }} · {{ model.api_type }}</code>
          </div>
          <div>
            <span>{{ t('Thinking / effort') }}</span
            ><code>{{ model.thinking ?? '—' }} · {{ model.reasoning_effort ?? '—' }}</code>
          </div>
        </div>
        <p v-else class="info-empty">{{ t('Model information is not available.') }}</p>
      </section>

      <section class="info-section">
        <h3>
          <Activity :size="14" /> {{ t('Usage') }}
          <span v-if="usageRevision">{{ t('rev {revision}', { revision: usageRevision }) }}</span>
        </h3>
        <div v-if="usage" class="info-model">
          <div>
            <span>{{ t('Input tokens') }}</span><code>{{ formatTokenCount(usage.input_tokens) }}</code>
          </div>
          <div>
            <span>{{ t('Output tokens') }}</span><code>{{ formatTokenCount(usage.output_tokens) }}</code>
          </div>
          <div>
            <span>{{ t('Cache hit') }}</span
            ><code
              >{{ formatTokenCount(usage.cache_hit_tokens) }} /
              {{ formatTokenCount(usage.cache_reported_input_tokens) }}</code
            >
          </div>
          <div>
            <span>{{ t('Hit rate') }}</span
            ><code :title="usageHitRate?.title">{{ usageHitRate?.value ?? t('Unknown') }}</code>
          </div>
          <div>
            <span>{{ t('Inferences') }}</span><code>{{ formatTokenCount(usage.inference_count) }}</code>
          </div>
        </div>
        <p v-if="selectedAgentUsageError" class="info-error">
          {{ t('Usage error') }} · {{ selectedAgentUsageError }}
        </p>
        <p v-else-if="!usage" class="info-empty">{{ t('Usage snapshot is not loaded.') }}</p>
      </section>

      <section class="info-section">
        <h3>
          <ShieldCheck :size="14" /> {{ t('Wrappers') }} <span>{{ wrapperOptions.options.length }}</span>
        </h3>
        <div v-if="wrapperOptions.options.length" class="info-list">
          <div
            v-for="resource in wrapperOptions.resources"
            :key="resource.alias"
            class="info-row"
            :title="resource.path"
          >
            <ShieldCheck :size="13" />
            <code>{{ resource.alias }}</code>
            <span v-if="resource.alias === wrapperActive" class="info-badge">{{ t('active') }}</span>
          </div>
        </div>
        <p v-else class="info-empty">{{ t('No wrappers imported.') }}</p>
      </section>

      <section class="info-section">
        <h3>
          <Wrench :size="14" /> {{ t('Tools') }} <span>{{ tools.length }}</span>
        </h3>
        <div v-if="tools.length" class="info-list">
          <details v-for="tool in tools" :key="tool.alias" class="info-tool">
            <summary>
              <code>{{ tool.alias }}</code>
              <span>{{ tool.description }}</span>
            </summary>
            <p class="info-description">{{ tool.description }}</p>
            <p class="info-path">{{ tool.script_path }}</p>
            <p v-if="tool.owner_task_id" class="info-path">{{ t('owner: {id}', { id: tool.owner_task_id }) }}</p>
            <pre v-if="tool.input_schema">{{ JSON.stringify(tool.input_schema, null, 2) }}</pre>
            <pre v-if="tool.binding !== null">{{ JSON.stringify(tool.binding, null, 2) }}</pre>
          </details>
        </div>
        <p v-else class="info-empty">{{ t('No tools imported.') }}</p>
      </section>

      <section class="info-section">
        <h3>
          <Boxes :size="14" /> {{ t('Tasks') }} <span>{{ tasks.length }}</span>
        </h3>
        <div v-if="tasks.length" class="info-list">
          <details v-for="task in tasks" :key="task.task_id" class="info-task">
            <summary>
              <code>{{ task.alias }}</code>
              <span class="info-badge">{{ task.returned ? t('returned') : t('running') }}</span>
              <small>{{ task.task_id }}</small>
            </summary>
            <p class="info-path">{{ t('call: {id}', { id: task.call_id }) }}</p>
            <p v-if="task.error" class="info-error">{{ t('Task error') }} · {{ task.error.code }}</p>
            <pre v-if="task.output.length">{{ outputText(task.output) }}</pre>
          </details>
        </div>
        <p v-else class="info-empty">{{ t('No active tasks.') }}</p>
      </section>

      <section class="info-section">
        <h3>
          <History :size="14" /> {{ t('Context') }} <span>{{ history.length }}</span>
          <span v-if="olderPending" class="info-loading">{{ t('loading…') }}</span>
        </h3>
        <p v-if="selectedMemoryError" class="info-error">
          {{ t('Context error') }} · {{ selectedMemoryError }}
        </p>
        <div
          ref="historyList"
          class="info-history"
          :aria-label="t('Agent history')"
          @scroll="onHistoryScroll"
        >
          <details v-for="message in history" :key="message.key" class="info-history-entry">
            <summary class="info-history-row">
              <span v-if="message.created_at_ms > 0" class="info-history-time">{{
                formatRecordTime(message.created_at_ms, true)
              }}</span>
              <span class="info-badge">{{ messageType(message) }}</span>
              <span class="info-history-seq">{{ t('context') }}</span>
              <span class="info-history-text">{{ historyPreview(message) }}</span>
              <ChevronRight class="info-history-caret" :size="12" />
            </summary>
            <pre class="info-history-detail">{{ historyDetail(message) }}</pre>
          </details>
          <p v-if="!history.length" class="info-empty">{{ t('No context messages.') }}</p>
        </div>
      </section>
      </div>
    </template>
  </div>
</template>
