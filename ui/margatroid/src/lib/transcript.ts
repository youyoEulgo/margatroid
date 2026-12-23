import { computed, watch, type Ref } from 'vue';

const NEAR_BOTTOM = 80;

// Only downward input resumes following. A shorter transcript can clamp scrollTop
// without the reader having scrolled up (e.g. when Processing is replaced).
export function followsScroll(follow: boolean, delta: number, remaining: number) {
  if (delta < 0) return false;
  return follow || (delta > 0 && remaining <= NEAR_BOTTOM);
}

// A Block window can lose rows at the head while new rows arrive at the tail.
// Restore the first surviving visible element, not the change in total height.
export function readingAnchor(list: HTMLElement) {
  const viewport = list.getBoundingClientRect();
  const visible: { row: Element; top: number }[] = [];
  for (const row of list.querySelectorAll('.message-flow > article')) {
    const rect = row.getBoundingClientRect();
    if (rect.top >= viewport.bottom) break;
    if (rect.bottom > viewport.top) visible.push({ row, top: rect.top });
  }
  return () => {
    const anchor = visible.find(({ row }) => list.contains(row));
    if (anchor) list.scrollTop += anchor.row.getBoundingClientRect().top - anchor.top;
  };
}

export function useTranscript(
  listRef: Ref<HTMLElement | null>,
  route: Ref<string>,
  content: () => string,
  loadOlder: () => void,
) {
  // The scrollport has one normal-flow child and a bottom scroll origin.
  // At zero the browser keeps the tail pinned as part of layout, with no
  // read/scroll/write cycle for chunks, image loads or composer resizing.
  let following = true;
  let lastTop = 0;
  let restore: (() => void) | undefined;
  function resumeMessages() {
    following = true;
    restore = undefined;
    lastTop = 0;
    if (listRef.value) listRef.value.scrollTop = 0;
  }

  watch(route, resumeMessages, { flush: 'sync' });
  const change = computed(content);
  watch(change, () => {
    const list = listRef.value;
    restore = list && !following ? readingAnchor(list) : undefined;
  });
  watch(change, () => {
    const list = listRef.value;
    if (!list) return;
    if (!following) {
      restore?.();
      lastTop = list.scrollTop;
    } else if (lastTop !== 0) {
      resumeMessages();
    }
    restore = undefined;
  }, { flush: 'post' });

  function onMessageWheel(event: WheelEvent) {
    const list = listRef.value;
    if (!list) return;
    following = followsScroll(following, event.deltaY, -list.scrollTop);
    if (event.deltaY < 0 && list.scrollHeight - list.clientHeight + list.scrollTop <= 1)
      loadOlder();
  }

  function onMessageScroll() {
    const list = listRef.value;
    if (!list) return;
    const delta = list.scrollTop - lastTop;
    lastTop = list.scrollTop;
    following = followsScroll(following, delta, -lastTop);
    if (delta < 0 && list.scrollHeight - list.clientHeight + lastTop <= 96) loadOlder();
  }

  // A directive only runs this hook on insertion, never on a stream update.
  const vMessageIn = {
    beforeMount(row: HTMLElement) {
      if (following) row.setAttribute('data-message-in', '');
    },
  };
  return { onMessageScroll, onMessageWheel, resumeMessages, vMessageIn };
}
