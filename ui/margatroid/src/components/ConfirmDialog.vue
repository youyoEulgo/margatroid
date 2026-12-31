<script setup lang="ts">
import { t } from '@/i18n';
import { nextTick, onBeforeUnmount, onMounted, ref, useId, watch } from 'vue';
import type { ConfirmRequest } from '@/lib/confirm';

const props = defineProps<{ request: ConfirmRequest | null }>();
const emit = defineEmits<{ accept: []; dismiss: [] }>();

const id = useId();
const dialog = ref<HTMLDialogElement | null>(null);
const cancelButton = ref<HTMLButtonElement | null>(null);
const acceptButton = ref<HTMLButtonElement | null>(null);

function show() {
  const element = dialog.value;
  if (!element || element.open) return;
  // WKWebView can drop window.confirm silently, so the question lives in the page.
  element.showModal();
  // Cancel keeps the initial focus so a stray Enter cannot confirm a deletion;
  // a report-only dialog has only its acknowledging button.
  void nextTick(() => {
    const button = cancelButton.value ?? acceptButton.value;
    if (button && typeof button.focus === 'function')
      button.focus({ preventScroll: true });
  });
}

function hide() {
  const element = dialog.value;
  // A queued close event can arrive after the next question opens. Only the
  // explicit actions and cancel event should settle the pending question.
  if (element?.open) element.close();
}

watch(() => props.request, (request) => (request ? show() : hide()), {
  flush: 'post',
});

// The first question can already be pending when the panel mounts.
onMounted(() => {
  if (props.request) show();
});

// Escape answers this question only; the parent panel stays open behind it.
function onKeydown(event: KeyboardEvent) {
  if (event.key !== 'Escape' || event.isComposing) return;
  event.preventDefault();
  event.stopPropagation();
  emit('dismiss');
}

// The native cancel event would close the dialog behind our back.
function onNativeCancel(event: Event) {
  event.preventDefault();
  emit('dismiss');
}

function confirmDisabled() {
  return props.request?.confirmDisabled?.() ?? false;
}

onBeforeUnmount(hide);
</script>

<template>
  <dialog
    ref="dialog"
    class="dialog confirm-dialog"
    role="alertdialog"
    aria-modal="true"
    :aria-labelledby="`${id}-title`"
    :aria-describedby="request?.message ? `${id}-message` : undefined"
    @cancel="onNativeCancel"
    @keydown="onKeydown"
    @click.self="emit('dismiss')"
  >
    <header class="dialog-header">
      <h2 :id="`${id}-title`">{{ request?.title }}</h2>
    </header>
    <p v-if="request?.message" :id="`${id}-message`" class="confirm-message">
      {{ request.message }}
    </p>
    <footer class="dialog-actions">
      <button
        v-if="request?.cancelable !== false"
        ref="cancelButton"
        type="button"
        class="secondary-button"
        @click="emit('dismiss')"
      >
        {{ t('Cancel') }}
      </button>
      <button
        ref="acceptButton"
        type="button"
        class="primary-button confirm-accept"
        :class="{ danger: request?.danger }"
        :disabled="confirmDisabled()"
        @click="emit('accept')"
      >
        {{ request?.confirmLabel }}
      </button>
    </footer>
  </dialog>
</template>

<style scoped>
.confirm-dialog {
  width: min(400px, 100vw - 32px);
  margin: auto;
  color: var(--mg-text-primary);
  white-space: normal;
}

.confirm-dialog::backdrop {
  background: rgba(15, 17, 21, 0.42);
  backdrop-filter: blur(3px);
}

.dialog-header {
  margin-bottom: 10px;
}

.dialog-header h2 {
  margin: 0;
  outline: none;
}

.confirm-message {
  margin: 0;
  color: var(--mg-text-secondary);
  font-size: 14px;
  line-height: 1.55;
  text-wrap: pretty;
}

.dialog-actions {
  flex-wrap: wrap;
}

.dialog-actions button {
  appearance: none;
  border: 0;
}

.confirm-dialog .secondary-button {
  background: var(--mg-bg-hover);
}

.confirm-dialog .secondary-button:hover {
  background: var(--mg-bg-active);
}

.confirm-accept.danger {
  background: color-mix(in srgb, var(--mg-error) 80%, black);
}

.confirm-accept.danger:hover:not(:disabled) {
  background: color-mix(in srgb, var(--mg-error) 70%, black);
}

.confirm-accept:disabled {
  opacity: 0.55;
  cursor: default;
}
</style>
