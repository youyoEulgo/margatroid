<script setup lang="ts">
import { t } from '@/i18n';

const name = defineModel<string>({ required: true });
defineProps<{ busy: boolean; loading: boolean }>();
const emit = defineEmits<{ refresh: []; create: [] }>();
</script>

<template>
  <div class="advanced-section-heading snapshot-heading">
    <div>
      <strong>{{ t('Snapshots · all Blocks') }}</strong>
      <span>{{
        t(
          'Restore returns every Block to the saved timeline; settings and running tasks are unchanged.',
        )
      }}</span>
    </div>
    <button
      type="button"
      class="secondary-button"
      :disabled="busy || loading"
      @click="emit('refresh')"
    >
      {{ loading ? t('Loading') : t('Refresh') }}
    </button>
  </div>
  <form class="snapshot-create" @submit.prevent="!busy && !loading && emit('create')">
    <input
      v-model="name"
      class="field-input"
      :placeholder="t('Snapshot name (optional)')"
      :aria-label="t('Snapshot name (optional)')"
      :disabled="busy || loading"
    />
    <button type="submit" class="primary-button" :disabled="busy || loading">
      {{ t('Create snapshot') }}
    </button>
  </form>
</template>

<style scoped>
.snapshot-heading {
  display: grid;
  grid-template-columns: minmax(0, 1fr) auto;
}
.snapshot-create {
  display: grid;
  grid-template-columns: minmax(0, 1fr) auto;
  gap: 8px;
  margin: 4px 0;
}
.snapshot-create input {
  min-width: 0;
  min-height: 36px;
  font-size: 13px;
}
</style>
