<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref } from 'vue';
import { t } from '@/i18n';

const width = defineModel<number>({ required: true });
const min = 256;
const viewport = ref(window.innerWidth);
const max = computed(() => Math.min(640, Math.floor(viewport.value / 2)));
const key = 'margatroid.sidebarWidth';
let preferred = width.value;
let drag: { id: number; offset: number } | undefined;

function constrain() {
  viewport.value = window.innerWidth;
  width.value = Math.max(min, Math.min(max.value, preferred));
}
function save() {
  preferred = width.value;
  try {
    localStorage.setItem(key, String(preferred));
  } catch {
    /* Storage can be disabled. */
  }
}
function start(event: PointerEvent) {
  if (event.button !== 0 || drag) return;
  (event.currentTarget as HTMLElement).setPointerCapture(event.pointerId);
  drag = { id: event.pointerId, offset: event.clientX - width.value };
}
function move(event: PointerEvent) {
  if (drag?.id !== event.pointerId) return;
  preferred = Math.round(event.clientX - drag.offset);
  constrain();
}
function end(event: PointerEvent) {
  if (event.pointerId !== drag?.id) return;
  drag = undefined;
  save();
}
function adjust(delta: number) {
  preferred = width.value + delta;
  constrain();
  save();
}
onMounted(() => {
  try {
    const stored = Number(localStorage.getItem(key));
    if (stored >= min && stored <= 640) preferred = stored;
  } catch {
    /* Use the default width. */
  }
  constrain();
  window.addEventListener('resize', constrain);
});
onBeforeUnmount(() => window.removeEventListener('resize', constrain));
</script>

<template>
  <div
    class="sidebar-divider"
    role="separator"
    tabindex="0"
    aria-orientation="vertical"
    :aria-label="t('Resize sidebar')"
    :aria-valuemin="min"
    :aria-valuemax="max"
    :aria-valuenow="width"
    @pointerdown="start"
    @pointermove="move"
    @lostpointercapture="end"
    @keydown.left.prevent="adjust(-16)"
    @keydown.right.prevent="adjust(16)"
    @dblclick="adjust(280 - width)"
  ></div>
</template>

<style scoped>
.sidebar-divider {
  position: relative;
  z-index: 5;
  flex: 0 0 10px;
  margin: 0 -5px;
  cursor: col-resize;
  touch-action: none;
  user-select: none;
}
.sidebar-divider:is(:hover, :focus-visible, :active)::after {
  position: absolute;
  inset: 0 4px;
  content: '';
  background: var(--mg-brand);
}
@media (max-width: 760px) {
  .sidebar-divider {
    display: none;
  }
}
</style>
