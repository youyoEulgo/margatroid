<script setup lang="ts">
import { computed, ref } from "vue";
import { Check, ShieldCheck, ShieldOff } from "lucide-vue-next";
import { useWorkbenchStore } from "@/stores/workbench";

const store = useWorkbenchStore();
const active = computed(() => store.selectedAgentState?.wrapper);
const options = computed(() => [
  ...store.wrapperOptions.resources,
  { alias: null, path: "Run tools directly without a sandbox wrapper" },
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
    notice.value = "Switching sandbox…";
    await store.setAgentWrapper(alias);
    switched = true;
    checkTarget();
    notice.value = "Sandbox switched. Saving startup choice…";
    // This key belongs to Assistant, not the shared wrapper operation.
    if (alias === null) await store.deleteAgentConfig("execution.wrapper");
    else await store.setAgentConfig("execution.wrapper", alias);
    notice.value = `${alias ?? "No Sandbox"} saved for restart. Running tools are unchanged.`;
  } catch (error) {
    failed.value = true;
    const message = error instanceof Error ? error.message : "Request failed";
    notice.value = switched
      ? `Sandbox switched, but saving was not confirmed. Restart may restore the previous choice. ${message}`
      : `Switch not confirmed. Startup settings were not changed. ${message}`;
  } finally {
    busy.value = false;
  }
}
</script>

<template>
  <section class="tool-resource-group">
    <div class="tool-resource-heading"><span>Sandbox</span><span>New tools only</span></div>
    <div class="tool-resource-list" role="group" aria-label="Sandbox">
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
        <code>{{ option.alias ?? 'No Sandbox' }}</code>
        <Check v-if="active === option.alias" :size="14" aria-label="Active" />
      </button>
    </div>
    <dialog ref="warning" aria-labelledby="sandbox-warning" aria-describedby="sandbox-risk"
      @keydown.esc.stop @close="pendingTarget = undefined">
      <h3 id="sandbox-warning">Disable the sandbox for this Agent?</h3>
      <p id="sandbox-risk">Future tools will run directly with the host user's permissions.
        This choice will also be saved for restart. Running tools are unchanged.</p>
      <footer>
        <button type="button" autofocus @click="warning?.close()">Cancel</button>
        <button type="button" class="disable" @click="confirmDirect"
          :disabled="busy || !store.selectedAgentReady || store.connectionStatus !== 'online'">
          Disable sandbox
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
p { margin-top: 10px; overflow-wrap: anywhere; }
dialog {
  width: min(380px, 90vw);
  margin: auto;
  padding: 20px;
  border: 1px solid var(--mg-border);
  border-radius: 14px;
  background: var(--mg-bg-elevated);
  color: var(--mg-text-primary);
  font-size: 14px;
  line-height: 1.5;
  white-space: normal;
}
dialog::backdrop { background: rgb(0 0 0 / 40%); }
footer { display: flex; justify-content: flex-end; gap: 8px; margin-top: 18px; }
footer button { background: var(--mg-bg-active); padding: 7px 12px; border-radius: 8px; }
footer .disable { background: #b42318; color: white; }
</style>
