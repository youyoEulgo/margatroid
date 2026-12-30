<script setup lang="ts">
import { t } from '@/i18n';
import { ref } from 'vue';
import { AlarmClock, Check, ChevronDown, Copy, Send } from 'lucide-vue-next';
import type { ConversationEntry } from '@/stores/workbench';
import {
  tagGroupEntryText,
  tagGroupLabel,
  thinkingSummary,
  toolCallLabel,
  type TranscriptRow,
} from '@/lib/conversationDisplay';
import { formatToolPayload } from '@/lib/format';
import { renderMarkdown } from '@/lib/markdown';
import { formatRecordTime } from '@/lib/time';
import { imageSource } from '@/lib/images';
import ImagePreview from '@/components/ImagePreview.vue';
import { previewImageFromTarget, type PreviewImage } from '@/lib/imagePreview';

const props = defineProps<{
  row: TranscriptRow;
  endpoint: string;
  copiedKey: string;
}>();

const noticeOpen = ref(false);
const preview = ref<PreviewImage | null>(null);
const emit = defineEmits<{ copy: [message: ConversationEntry] }>();

function formatTime(timestamp: number) {
  return formatRecordTime(timestamp);
}

function toolResult(message: ConversationEntry, id: string) {
  return message.toolResults?.get(id) ?? null;
}

function toolState(message: ConversationEntry, id: string): 'pending' | 'done' | 'failed' {
  const result = toolResult(message, id);
  if (!result) return 'pending';
  return result.failed ? 'failed' : 'done';
}

function markdownContext(message: ConversationEntry) {
  return {
    workspace: message.workspaceKey,
    endpoint: props.endpoint,
  };
}

function copyMessage(message: ConversationEntry) {
  emit('copy', message);
}

function onTranscriptClick(event: MouseEvent) {
  if (event.defaultPrevented) return; // The desktop bridge already handled the link.
  const link =
    event.target instanceof Element ? event.target.closest<HTMLAnchorElement>('a[href]') : null;
  if (link) {
    // Sandboxed srcdoc Drivers cannot download. Forward only a user's click on
    // a rewritten workspace link to the same-origin shell, not arbitrary popups.
    if (
      event.isTrusted &&
      link.hasAttribute('download') &&
      window.frameElement &&
      !event.altKey &&
      !event.ctrlKey &&
      !event.metaKey &&
      !event.shiftKey
    ) {
      const host = window.parent.document;
      const download = host.createElement('a');
      download.href = link.href;
      download.download = '';
      download.target = '_blank';
      download.rel = 'noopener noreferrer';
      event.preventDefault();
      host.body.append(download);
      download.click();
      download.remove();
    }
    return;
  }
  const image = previewImageFromTarget(event.target);
  if (!image) return;
  event.preventDefault();
  event.stopPropagation();
  preview.value = image;
}
</script>

<template>
  <article
    v-if="row.notice"
    class="message-row message-delegation"
    @click="onTranscriptClick"
  >
    <details @toggle="noticeOpen = ($event.currentTarget as HTMLDetailsElement).open">
      <summary>
        <AlarmClock v-if="row.kind === 'alarm'" :size="14" aria-hidden="true" />
        <Send v-else :size="14" aria-hidden="true" />
        <span class="delegation-title">{{ row.notice.title }}</span>
        <span class="delegation-source" :title="row.notice.source">{{
          row.notice.source
        }}</span>
        <time
          v-if="row.message.timestamp > 0"
          class="message-time"
          :datetime="new Date(row.message.timestamp).toISOString()"
          >{{ formatTime(row.message.timestamp) }}</time
        >
        <ChevronDown class="delegation-caret" :size="14" aria-hidden="true" />
      </summary>
      <div v-if="noticeOpen" class="delegation-body">
        <div class="delegation-text">{{ row.message.content }}</div>
        <div v-if="row.message.images?.length" class="image-row history-image-row">
          <img
            v-for="(image, index) in row.message.images"
            :key="index"
            :src="imageSource(image)"
            :alt="t('Image {number}', { number: index + 1 })"
            loading="lazy"
          />
        </div>
        <button
          v-if="row.message.content"
          type="button"
          class="message-copy"
          :title="t('Copy message')"
          :aria-label="t('Copy message')"
          @click="copyMessage(row.message)"
        >
          <Check v-if="copiedKey === row.message.key" :size="13" />
          <Copy v-else :size="13" />
        </button>
      </div>
    </details>
    <ImagePreview
      v-if="preview"
      :src="preview.src"
      :alt="preview.alt"
      @close="preview = null"
    />
  </article>
  <article
    v-else
    :class="['message-row', `message-row--${row.role}`, `message-kind--${row.kind}`]"
    @click="onTranscriptClick"
  >
    <div class="message-body">
      <details
        v-if="row.kind === 'tagGroup'"
        :class="[
          'message-disclosure',
          'message-tag-group',
          row.message.tagGroup?.status === 'failed' ? 'message-tag-group--failed' : '',
        ]"
      >
        <summary>
          <span>{{ tagGroupLabel(row.message.tagGroup) }}</span>
        </summary>
        <div class="tag-group-entries">
          <div
            v-for="entry in row.message.tagGroup?.entries ?? []"
            :key="entry.key"
            class="tag-group-entry"
          >
            <span class="tag-group-role">{{ t(entry.role) }}</span>
            <span class="tag-group-text">{{ tagGroupEntryText(entry) }}</span>
          </div>
        </div>
      </details>
      <div
        v-else-if="row.kind === 'images'"
        class="image-row history-image-row"
        :aria-label="t('Message images')"
      >
        <img
          v-for="(image, index) in row.message.images ?? []"
          :key="index"
          :src="imageSource(image)"
          :alt="t('Image {number}', { number: index + 1 })"
          loading="lazy"
        />
      </div>
      <details v-else-if="row.kind === 'thinking'" class="message-disclosure message-thinking">
        <summary>
          <span class="thinking-preview">{{ thinkingSummary(row.message) }}</span>
          <span class="thinking-expanded">{{ t('Thinking') }}</span>
        </summary>
        <p>{{ row.message.thinking }}</p>
      </details>
      <div v-else-if="row.kind === 'error'" class="message-content message-content--plain">
        {{ row.message.content }}
      </div>
      <div
        v-else-if="row.kind === 'content'"
        class="message-content"
        v-html="renderMarkdown(row.message.content, markdownContext(row.message))"
      ></div>
      <details
        v-else-if="row.kind === 'toolResult'"
        :class="[
          'message-disclosure',
          'tool-call-row',
          row.message.failed ? 'tool-call-row--failed' : 'tool-call-row--done',
        ]"
      >
        <summary>
          <span>{{ row.message.toolName || t('tool') }}</span>
        </summary>
        <pre v-if="row.message.content" class="message-pre">{{
          formatToolPayload(row.message.content)
        }}</pre>
        <div
          v-if="row.message.images?.length"
          class="image-row history-image-row"
          :aria-label="t('Tool result images')"
        >
          <img
            v-for="(image, index) in row.message.images"
            :key="index"
            :src="imageSource(image)"
            :alt="t('Tool image {number}', { number: index + 1 })"
            loading="lazy"
          />
        </div>
      </details>
      <details
        v-else-if="row.kind === 'tool' && row.tool"
        :class="[
          'message-disclosure',
          'tool-call-row',
          `tool-call-row--${toolState(row.message, row.tool.id)}`,
        ]"
      >
        <summary>
          <span>{{ toolCallLabel(row.tool) }}</span>
        </summary>
        <pre class="message-pre">{{ formatToolPayload(row.tool.arguments ?? {}) }}</pre>
        <template v-if="toolResult(row.message, row.tool.id)">
          <pre v-if="toolResult(row.message, row.tool.id)?.content" class="message-pre">{{
            formatToolPayload(toolResult(row.message, row.tool.id)?.content)
          }}</pre>
          <div
            v-if="toolResult(row.message, row.tool.id)?.images?.length"
            class="image-row history-image-row"
            :aria-label="t('Tool result images')"
          >
            <img
              v-for="(image, index) in toolResult(row.message, row.tool.id)?.images ?? []"
              :key="index"
              :src="imageSource(image)"
              :alt="t('Tool image {number}', { number: index + 1 })"
              loading="lazy"
            />
          </div>
        </template>
      </details>
      <div v-else-if="row.kind === 'meta'" class="message-meta">
        <button
          class="message-copy"
          type="button"
          :title="row.message.content ? t('Copy message') : t('Nothing to copy')"
          :aria-label="row.message.content ? t('Copy message') : t('Nothing to copy')"
          :disabled="!row.message.content"
          @click="copyMessage(row.message)"
        >
          <Check v-if="copiedKey === row.message.key" :size="13" />
          <Copy v-else :size="13" />
        </button>
        <span v-if="row.message.timestamp > 0" class="message-time">{{
          formatTime(row.message.timestamp)
        }}</span>
      </div>
    </div>
    <ImagePreview
      v-if="preview"
      :src="preview.src"
      :alt="preview.alt"
      @close="preview = null"
    />
  </article>
</template>
