<script setup lang="ts">
import { computed, ref } from "vue";
import { Check, ShieldCheck, ShieldOff } from "lucide-vue-next";
import { useWorkbenchStore } from "@/stores/workbench";

const store = useWorkbenchStore();
const active = computed(() => store.selectedAgentState?.sandbox);
const options = computed(() => [
  ...store.sandboxOptions.resources,
  { alias: null, path: "Run tools directly without a sandbox wrapper" },
]);
const busy = ref(false);
const notice = ref("");
const failed = ref(false);

async function select(alias: string | null) {
  if (busy.value || !store.selectedAgentReady) return;
  if (alias === null && !window.confirm(
    "Disable the sandbox for this Agent? Future tools will run directly with the host user's permissions. This choice will also be saved for restart.",
  )) return;
  busy.value = true;
  failed.value = false;
  notice.value = "Switching sandbox…";
  let switched = false;
  try {
    const checkTarget = store.captureAgentTarget();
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
</style>
