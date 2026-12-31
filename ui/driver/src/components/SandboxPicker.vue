<script setup lang="ts">
import { t } from '@/i18n';
import { computed, ref } from "vue";
import { Check, ShieldCheck, ShieldOff } from "lucide-vue-next";
import ConfirmDialog from "@/components/ConfirmDialog.vue";
import { useConfirm } from "@/lib/confirm";
import { useWorkbenchStore } from "@/stores/workbench";

const store = useWorkbenchStore();
const active = computed(() => store.selectedAgentState?.wrapper);
const options = computed(() => [
  ...store.wrapperOptions.resources,
  { alias: null, path: t('Run tools directly without a sandbox wrapper') },
]);
const busy = ref(false);
const notice = ref("");
const failed = ref(false);
const {
  request: confirmRequest,
  ask: askConfirm,
  accept: confirmAccept,
  dismiss: confirmDismiss,
} = useConfirm();

// Switching and confirming both need the same ready, connected Agent.
function cannotSwitch() {
  return busy.value || !store.selectedAgentReady || store.connectionStatus !== 'online';
}

async function select(alias: string | null) {
  if (busy.value || !store.selectedAgentReady) return;
  let switched = false;
  try {
    const checkTarget = store.captureAgentTarget();
    if (alias === null) {
      const confirmed = await askConfirm({
        title: t('Disable sandbox for this Agent?'),
        message: t("New tools will run with the host user's permissions. This setting persists after restart. Running tools are unaffected."),
        confirmLabel: t('Disable sandbox'),
        danger: true,
        confirmDisabled: cannotSwitch,
      });
      if (!confirmed || cannotSwitch()) return;
    }
    checkTarget();
    busy.value = true;
    failed.value = false;
    notice.value = t('Switching sandbox…');
    await store.setAgentWrapper(alias);
    switched = true;
    checkTarget();
    notice.value = t('Sandbox switched. Saving startup choice…');
    // This key belongs to Assistant, not the shared wrapper operation.
    if (alias === null) await store.deleteAgentConfig("execution.wrapper");
    else await store.setAgentConfig("execution.wrapper", alias);
    notice.value = t('{alias} saved for restart. Running tools are unchanged.', { alias: alias ?? 'No Sandbox' });
  } catch (error) {
    failed.value = true;
    const message = error instanceof Error ? error.message : t('Request failed');
    notice.value = switched
      ? t('Sandbox switched, but saving was not confirmed. Restart may restore the previous choice. {message}', { message })
      : t('Switch not confirmed. Startup settings were not changed. {message}', { message });
  } finally {
    busy.value = false;
  }
}
</script>

<template>
  <section class="tool-resource-group">
    <div class="tool-resource-heading"><span>Sandbox</span><span>{{ t('New tools only') }}</span></div>
    <div class="tool-resource-list" role="group" aria-label="Sandbox">
      <button
        v-for="option in options"
        :key="option.alias ?? ''"
        type="button"
        class="tool-resource-row sandbox-choice"
        :class="{ direct: option.alias === null }"
        :title="option.path"
        :aria-pressed="active === option.alias"
        :disabled="cannotSwitch()"
        @click="select(option.alias)"
      >
        <ShieldOff v-if="option.alias === null" :size="14" />
        <ShieldCheck v-else :size="14" />
        <code>{{ option.alias ?? 'No Sandbox' }}</code>
        <Check v-if="active === option.alias" :size="14" :aria-label="t('Active')" />
      </button>
    </div>
    <ConfirmDialog :request="confirmRequest" @accept="confirmAccept" @dismiss="confirmDismiss" />
    <p v-if="notice" role="status" :class="failed ? 'advanced-error' : 'advanced-notice'">{{ notice }}</p>
  </section>
</template>

<style scoped>
.sandbox-choice {
  border: 1px solid transparent;
  background: transparent;
  text-align: left;
  cursor: pointer;
}
.sandbox-choice:hover:not(:disabled), .sandbox-choice[aria-pressed="true"] {
  background: var(--mg-bg-active);
  border-color: var(--mg-border);
}
.sandbox-choice[aria-pressed="true"] svg { color: var(--mg-brand); }
.sandbox-choice.direct :is(code, svg) { color: var(--mg-error); }
.sandbox-choice:disabled { opacity: .6; cursor: default; }
p[role="status"] { margin-top: 10px; overflow-wrap: anywhere; }
</style>
