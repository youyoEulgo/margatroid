<script setup lang="ts">
import { AlertTriangle, X } from 'lucide-vue-next';
import type { DriverAlert } from '@/lib/driverState';

defineProps<{
  alerts: DriverAlert[];
  contextError?: string;
}>();

const emit = defineEmits<{ dismiss: [id: string] }>();

function detailsText(details: unknown): string {
  try {
    return JSON.stringify(details, null, 2) ?? String(details);
  } catch {
    return String(details);
  }
}
</script>

<template>
  <section
    v-if="alerts.length || contextError"
    class="driver-alert-dock"
    aria-live="assertive"
    aria-label="Driver errors"
  >
    <article
      v-for="alert in alerts"
      :key="alert.id"
      :class="['driver-alert', { 'driver-alert--quota': alert.quota }]"
      role="alert"
      :data-driver-alert="alert.id"
    >
      <div class="driver-alert-head">
        <AlertTriangle :size="16" aria-hidden="true" />
        <strong class="driver-alert-title">{{ alert.title }}</strong>
        <span v-if="alert.code && alert.code !== alert.title" class="driver-alert-code">
          {{ alert.code }}
        </span>
        <button
          type="button"
          class="icon-button driver-alert-dismiss"
          :title="`Dismiss ${alert.title}`"
          :aria-label="`Dismiss ${alert.title}`"
          @click="emit('dismiss', alert.id)"
        >
          <X :size="14" />
        </button>
      </div>
      <p class="driver-alert-message">{{ alert.message }}</p>
      <p v-if="alert.quota" class="driver-alert-hint">
        The request stopped because the model account has insufficient balance or quota. Check
        billing or credits, or choose another model, then try again.
      </p>
      <dl v-if="alert.meta.length" class="driver-alert-meta">
        <div v-for="item in alert.meta" :key="item.label">
          <dt>{{ item.label }}</dt>
          <dd>{{ item.value }}</dd>
        </div>
      </dl>
      <details v-if="alert.details !== null && alert.details !== undefined" class="driver-alert-details">
        <summary>Error details</summary>
        <pre>{{ detailsText(alert.details) }}</pre>
      </details>
    </article>
    <article v-if="contextError" class="driver-alert" role="alert">
      <div class="driver-alert-head">
        <AlertTriangle :size="16" aria-hidden="true" />
        <strong class="driver-alert-title">Context error</strong>
      </div>
      <p class="driver-alert-message">{{ contextError }}</p>
    </article>
  </section>
</template>
