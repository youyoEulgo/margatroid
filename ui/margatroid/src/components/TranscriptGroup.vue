<script setup lang="ts">
import { t } from '@/i18n';
import { nextTick, ref } from 'vue';
import type { ConversationEntry } from '@/stores/workbench';
import { collapsedGroupSummary, type CollapsedGroupInfo } from '@/lib/conversationDisplay';
import TranscriptRow from '@/components/TranscriptRow.vue';

defineProps<{
  group: CollapsedGroupInfo;
  endpoint: string;
  copiedKey: string;
}>();

// Avoid decoding tool payloads and mounting their images until requested.
// Keep nested disclosure state when the parent closes and opens again.
const visited = ref(false);
const expanded = ref(false);
const disclosure = ref<HTMLDetailsElement>();
const header = ref<HTMLElement>();
const footer = ref<HTMLButtonElement>();

// With a bottom-origin transcript the footer normally takes the place of
// the old summary. If the list is short, keep the header under the pointer.
async function toggle(event: MouseEvent) {
  const details = disclosure.value;
  const top = header.value;
  if (!details || !top) return;
  const trigger = event.currentTarget as HTMLElement;
  const y = trigger.getBoundingClientRect().top;
  const list = details.closest<HTMLElement>('.message-list');
  const opening = !details.open;
  if (opening) visited.value = true;
  expanded.value = opening;
  details.open = opening;
  if (!opening && trigger !== top) top.focus({ preventScroll: true });
  await nextTick();
  if (!list || !details.isConnected || details.open !== opening) return;
  const headerDelta = top.getBoundingClientRect().top - y;
  const bottom = opening ? footer.value?.getBoundingClientRect() : undefined;
  const footerDelta = bottom ? bottom.top - y : Infinity;
  // Do not scroll away from the live tail if the pointer already hits its footer.
  if (bottom && event.detail && event.clientY >= bottom.top && event.clientY < bottom.bottom)
    return;
  // In column-reverse scrollTop ranges from a negative minimum to zero.
  // A formerly short list can overflow for the first time on expansion:
  // the footer is then closer, but scrolling it up to the pointer is impossible.
  const minScroll = Math.min(0, list.clientHeight - list.scrollHeight);
  const reachable = (delta: number) =>
    list.scrollTop + delta >= minScroll - 1 && list.scrollTop + delta <= 1;
  const delta =
    reachable(footerDelta) &&
    (!reachable(headerDelta) || Math.abs(footerDelta) < Math.abs(headerDelta))
      ? footerDelta
      : headerDelta;
  if (Math.abs(delta) > 0.5) list.scrollTop += delta;
}
const emit = defineEmits<{ copy: [message: ConversationEntry] }>();
</script>

<template>
  <article class="message-row message-row--assistant message-kind--collapsed">
    <div class="message-body">
      <details class="message-disclosure message-collapsed-group" ref="disclosure">
        <summary ref="header" @click.prevent="toggle">
          <span>{{ collapsedGroupSummary(group, expanded) }}</span>
        </summary>
        <div v-if="visited" class="message-collapsed-entries">
          <TranscriptRow
            v-for="row in group.rows"
            :key="row.key"
            :row="row"
            :endpoint="endpoint"
            :copied-key="copiedKey"
            @copy="emit('copy', $event)"
          />
          <button
            ref="footer"
            type="button"
            class="message-collapse-bottom"
            :aria-label="t('Collapse {summary}', { summary: collapsedGroupSummary(group, true) })"
            @click="toggle"
          >
            <span>{{ collapsedGroupSummary(group, true) }}</span>
          </button>
        </div>
      </details>
    </div>
  </article>
</template>
