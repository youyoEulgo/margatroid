<script setup lang="ts">
import { t } from '@/i18n';
import { computed, nextTick, onBeforeUnmount, onMounted, ref } from 'vue';
import { X } from 'lucide-vue-next';
import { fitImagePreview, type ImageViewport } from '@/lib/imagePreview';

defineProps<{
  src: string;
  alt?: string;
}>();

const emit = defineEmits<{ close: [] }>();

const closeButton = ref<HTMLButtonElement | null>(null);
const imageElement = ref<HTMLImageElement | null>(null);
const viewport = ref<ImageViewport>({ width: 1024, height: 768 });
const natural = ref<ImageViewport | null>(null);

const fitted = computed(() =>
  natural.value ? fitImagePreview(natural.value, viewport.value) : null,
);
const imageStyle = computed(() =>
  fitted.value
    ? {
        width: `${fitted.value.width}px`,
        height: `${fitted.value.height}px`,
      }
    : undefined,
);

function close() {
  emit('close');
}

function onKeydown(event: KeyboardEvent) {
  if (event.key !== 'Escape') return;
  event.preventDefault();
  event.stopPropagation();
  close();
}

function onResize() {
  if (typeof window === 'undefined') return;
  viewport.value = { width: window.innerWidth, height: window.innerHeight };
}

function onLoad(event: Event) {
  const image = event.currentTarget as HTMLImageElement | null;
  if (!image) return;
  natural.value = { width: image.naturalWidth, height: image.naturalHeight };
}

onMounted(() => {
  if (typeof window !== 'undefined') {
    onResize();
    window.addEventListener('resize', onResize);
  }
  if (typeof document !== 'undefined') document.addEventListener('keydown', onKeydown);
  const image = imageElement.value;
  if (image?.complete && image.naturalWidth && image.naturalHeight)
    natural.value = { width: image.naturalWidth, height: image.naturalHeight };
  void nextTick(() => {
    if (typeof closeButton.value?.focus === 'function')
      closeButton.value.focus({ preventScroll: true });
  });
});

onBeforeUnmount(() => {
  if (typeof window !== 'undefined') window.removeEventListener('resize', onResize);
  if (typeof document !== 'undefined') document.removeEventListener('keydown', onKeydown);
});
</script>

<template>
  <Teleport to="body">
    <div
      class="image-preview"
      role="dialog"
      aria-modal="true"
      :aria-label="alt ? t('Image preview: {alt}', { alt }) : t('Image preview')"
      @click.self="close"
    >
      <button
        ref="closeButton"
        type="button"
        class="image-preview-close"
        :title="t('Close image preview')"
        :aria-label="t('Close image preview')"
        @click.stop="close"
      >
        <X :size="20" />
      </button>
      <img
        ref="imageElement"
        class="image-preview-image"
        :src="src"
        :alt="alt ?? ''"
        :style="imageStyle"
        @load="onLoad"
        @click.stop
      />
    </div>
  </Teleport>
</template>
