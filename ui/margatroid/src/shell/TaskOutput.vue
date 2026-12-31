<script setup lang="ts">
import { computed, ref, watch } from 'vue';
import { t } from '@/i18n';
import { isRecord } from '@/types/protocol';

const props = defineProps<{ output: unknown[] }>();
const detail = computed(() => {
  const item = props.output[0];
  if (props.output.length !== 1 || !isRecord(item)) return;
  const { type, seconds, wake_at, message, description, guide } = item;
  if (
    type === 'alarm' &&
    typeof seconds === 'number' &&
    Number.isInteger(seconds) &&
    seconds > 0 &&
    seconds <= 604800 &&
    typeof wake_at === 'number' &&
    Number.isSafeInteger(wake_at) &&
    typeof message === 'string'
  ) {
    return { type, seconds, wake_at, message } as const;
  }
  if (type === 'agent_introduce' && typeof description === 'string' && typeof guide === 'string') {
    return { type, description, guide } as const;
  }
});
const text = computed(() =>
  props.output
    .map((item) => (typeof item === 'string' ? item : JSON.stringify(item, null, 2)))
    .join('\n'),
);
const remaining = ref(0);
watch(
  () => detail.value?.wake_at,
  (deadline, _, cleanup) => {
    if (!deadline) return;
    let timer: ReturnType<typeof setTimeout>;
    function tick() {
      const alarm = detail.value;
      if (alarm?.type !== 'alarm') return;
      const ms = alarm.wake_at * 1000 - Date.now();
      remaining.value = Math.min(alarm.seconds, Math.max(0, Math.ceil(ms / 1000)));
      if (ms > 0) timer = setTimeout(tick, ms % 1000 || 1000);
    }
    tick();
    cleanup(() => clearTimeout(timer));
  },
  { immediate: true },
);

function duration(seconds: number) {
  return [Math.floor(seconds / 3600), Math.floor(seconds / 60) % 60, seconds % 60]
    .map((part) => String(part).padStart(2, '0'))
    .join(':');
}
</script>

<template>
  <dl v-if="detail" class="task-detail">
    <template v-if="detail.type === 'alarm'">
      <div>
        <dt>{{ t('Total duration') }}</dt>
        <dd class="clock">{{ duration(detail.seconds) }}</dd>
      </div>
      <div>
        <dt>{{ t('Remaining') }}</dt>
        <dd class="clock remaining" role="timer">{{ duration(remaining) }}</dd>
      </div>
      <div class="full">
        <dt>{{ t('Wake-up prompt') }}</dt>
        <dd>{{ detail.message }}</dd>
      </div>
    </template>
    <template v-else>
      <div class="full">
        <dt>{{ t('Description') }}</dt>
        <dd>{{ detail.description }}</dd>
      </div>
      <div class="full">
        <dt>{{ t('Delegation guide') }}</dt>
        <dd>{{ detail.guide }}</dd>
      </div>
    </template>
  </dl>
  <pre v-else>{{ text }}</pre>
</template>

<style scoped>
.task-detail {
  display: grid;
  grid-template-columns: repeat(2, minmax(0, 1fr));
  gap: 12px;
  margin: 0;
  padding: 12px;
  border-top: 1px solid var(--mg-border-l1);
  overflow-wrap: anywhere;
}
.full {
  grid-column: 1 / -1;
}
dt {
  color: var(--mg-text-tertiary);
  font-size: 11px;
}
dd {
  margin: 4px 0 0;
  white-space: pre-wrap;
  font-size: 13px;
  line-height: 1.55;
}
.clock {
  font: 600 15px var(--mg-font-mono);
}
.remaining {
  color: var(--mg-brand);
}
</style>
