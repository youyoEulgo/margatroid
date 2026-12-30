<script setup lang="ts">
import { t } from '@/i18n';
import { computed, ref } from "vue";
import { Check, ShieldCheck, ShieldOff } from "lucide-vue-next";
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
const warning = ref<HTMLDialogElement>();
let pendingTarget: (() => void) | undefined;

function confirmDirect() {
  const check = pendingTarget;
  pendingTarget = undefined;
  warning.value?.close();
  if (check) void select(null, check);
}

async function select(alias: string | null, confirmedTarget?: () => void) {
  if (busy.value || !store.selectedAgentReady) return;
  let switched = false;
  try {
    const checkTarget = confirmedTarget ?? store.captureAgentTarget();
    if (alias === null && !confirmedTarget) {
      // WKWebView may silently reject window.confirm in the Driver frame.
      pendingTarget = checkTarget;
      warning.value!.showModal();
      return;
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
    notice.value = t('{alias} saved for restart. Running tools are unchanged.', { alias: alias ?? t('No Sandbox') });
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
    <div class="tool-resource-heading"><span>{{ t('Sandbox') }}</span><span>{{ t('New tools only') }}</span></div>
    <div class="tool-resource-list" role="group" :aria-label="t('Sandbox')">
      <button
        v-for="option in options"
        :key="option.alias ?? ''"
        type="button"
        class="tool-resource-row sandbox-choice"
        :class="{ direct: option.alias === null }"
        :title="option.path"
        :aria-pressed="active === option.alias"
        :disabled="busy || !store.selectedAgentReady || store.connectionStatus !== 'online'"
        @click="select(option.alias)"
      >
        <ShieldOff v-if="option.alias === null" :size="14" />
        <ShieldCheck v-else :size="14" />
        <code>{{ option.alias ?? t('No Sandbox') }}</code>
        <Check v-if="active === option.alias" :size="14" :aria-label="t('Active')" />
      </button>
    </div>
    <dialog
      ref="warning"
      class="dialog sandbox-warning"
      aria-labelledby="sandbox-warning"
      aria-describedby="sandbox-risk"
      @keydown.esc.stop
      @close="pendingTarget = undefined"
    >
      <header class="dialog-header">
        <h2 id="sandbox-warning" tabindex="-1" autofocus>{{ t('Disable sandbox for this Agent?') }}</h2>
      </header>
      <p id="sandbox-risk">
        {{ t("New tools will run with the host user's permissions. This setting persists after restart. Running tools are unaffected.") }}
      </p>
      <footer class="dialog-actions">
        <button type="button" class="secondary-button" @click="warning?.close()">
          {{ t('Cancel') }}
        </button>
        <button
          type="button"
          class="primary-button disable-sandbox"
          :disabled="busy || !store.selectedAgentReady || store.connectionStatus !== 'online'"
          @click="confirmDirect"
        >
          {{ t('Disable sandbox') }}
        </button>
      </footer>
    </dialog>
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
.sandbox-warning {
  width: min(400px, 100vw - 32px);
  margin: auto;
  color: var(--mg-text-primary);
  white-space: normal;
}
.sandbox-warning::backdrop {
  background: rgba(15, 17, 21, 0.42);
  backdrop-filter: blur(3px);
}
.dialog-header { margin-bottom: 10px; }
.dialog-header h2 { margin: 0; outline: none; }
#sandbox-risk {
  margin: 0;
  color: var(--mg-text-secondary);
  font-size: 14px;
  line-height: 1.55;
  text-wrap: pretty;
}
.dialog-actions { flex-wrap: wrap; }
.dialog-actions button { appearance: none; border: 0; }
.secondary-button { background: var(--mg-bg-hover); }
.secondary-button:hover { background: var(--mg-bg-active); }
.primary-button.disable-sandbox { background: color-mix(in srgb, var(--mg-error) 80%, black); }
.disable-sandbox:hover:not(:disabled) { background: color-mix(in srgb, var(--mg-error) 70%, black); }
.disable-sandbox:disabled { opacity: .55; cursor: default; }
</style>
