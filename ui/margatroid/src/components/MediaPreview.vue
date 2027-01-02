<script setup lang="ts">
import { computed } from 'vue';
import { t } from '@/i18n';
import { MAX_BASE64_BYTES, decodedSize, validMedia } from '@/lib/media';
import type { Media } from '@/types/protocol';

const props = defineProps<{ item: Media; number: number }>();
const valid = computed(() => {
  const { media_type, data } = props.item;
  return data.length <= MAX_BASE64_BYTES && validMedia(media_type, data);
});
const source = computed(() => `data:${props.item.media_type};base64,${props.item.data}`);
</script>

<template>
  <span v-if="!valid">{{ t('Preview unavailable') }}</span>
  <!-- The Driver sandbox disallows downloads. Never embed a PDF as active content. -->
  <span v-else-if="item.media_type === 'application/pdf'" class="pdf">
    PDF {{ number }} · {{ decodedSize(item.data).toLocaleString() }} B
  </span>
  <img
    v-else-if="item.media_type.startsWith('image/')"
    :src="source"
    :alt="t('Image {number}', { number })"
    loading="lazy"
  />
  <audio
    v-else-if="item.media_type.startsWith('audio/')"
    controls
    preload="none"
    :src="source"
    :aria-label="t('Audio {number}', { number })"
  />
  <video
    v-else-if="item.media_type.startsWith('video/')"
    controls
    playsinline
    preload="none"
    :src="source"
    :aria-label="t('Video {number}', { number })"
  />
</template>

<style scoped>
audio,
video,
span {
  flex: none;
  align-self: center;
  max-width: 100%;
}
.pdf {
  background: var(--mg-bg-subtle);
  padding: 12px;
  border-radius: 8px;
}
video {
  height: 128px;
}
</style>
