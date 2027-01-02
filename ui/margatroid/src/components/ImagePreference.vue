<script setup lang="ts">
import { onBeforeUnmount, onMounted, ref } from 'vue';
import { t } from '@/i18n';
import { originalImages, setOriginalImages } from '@/lib/imagePreference';

const enabled = ref(originalImages());
const failed = ref(false);
function refresh() {
  enabled.value = originalImages();
}
function change(event: Event) {
  const input = event.target as HTMLInputElement;
  failed.value = !setOriginalImages(input.checked);
  if (failed.value) input.checked = enabled.value;
  else enabled.value = input.checked;
}
onMounted(() => window.addEventListener('storage', refresh));
onBeforeUnmount(() => window.removeEventListener('storage', refresh));
</script>

<template>
  <label class="image-preference">
    <input type="checkbox" :checked="enabled" @change="change" />
    <span>
      {{ t('Upload original images without compression') }}
      <span v-if="failed" class="form-error" role="alert">{{
        t('Could not save image preference')
      }}</span>
    </span>
  </label>
</template>

<style scoped>
.image-preference {
  display: flex;
  align-items: center;
  gap: 8px;
  cursor: pointer;
  font-size: 12px;
}
</style>
