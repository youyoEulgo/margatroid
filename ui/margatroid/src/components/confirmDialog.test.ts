/// <reference types="node" />
import { strict as assert } from 'node:assert';
import { test } from 'node:test';
import { createRenderer, h, markRaw, nextTick, ref } from 'vue';
import ConfirmDialog from './ConfirmDialog.vue';
import type { ConfirmRequest } from '../lib/confirm';

interface Host {
  parent: Host | null;
  children: Host[];
  props: Record<string, unknown>;
  text: string;
  open: boolean;
  shown: number;
  closed: number;
  focused: number;
}

function mountDialog(initial: ConfirmRequest | null) {
  class Element implements Host {
    parent: Host | null = null;
    children: Host[] = [];
    props: Record<string, unknown> = {};
    text = '';
    open = false;
    shown = 0;
    closed = 0;
    focused = 0;
    constructor(public type: unknown) {
      markRaw(this);
    }
    showModal() {
      if (this.open) throw new Error('InvalidStateError: dialog is already open');
      this.open = true;
      this.shown += 1;
    }
    close() {
      if (!this.open) return;
      this.open = false;
      this.closed += 1;
    }
    focus() {
      this.focused += 1;
    }
  }
  const renderer = createRenderer<Host, Host>({
    createElement: (type) => new Element(type),
    createText: (value) => Object.assign(new Element('text'), { text: value }),
    createComment: (value) => Object.assign(new Element('comment'), { text: value }),
    setText: (node, value) => {
      node.text = value;
    },
    setElementText: (node, value) => {
      node.text = value;
      node.children = [];
    },
    parentNode: (node) => node.parent,
    nextSibling: (node) => node.parent?.children[node.parent.children.indexOf(node) + 1] ?? null,
    patchProp: (node, key, _old, value) => {
      node.props[key] = value;
    },
    insert: (node, parent, anchor) => {
      if (node.parent) node.parent.children.splice(node.parent.children.indexOf(node), 1);
      node.parent = parent;
      const index = anchor ? parent.children.indexOf(anchor) : -1;
      if (index < 0) parent.children.push(node);
      else parent.children.splice(index, 0, node);
    },
    remove: (node) => {
      if (node.parent) node.parent.children.splice(node.parent.children.indexOf(node), 1);
      node.parent = null;
    },
  });
  const descendants = (node: Host): Host[] =>
    node.children.flatMap((child) => [child, ...descendants(child)]);
  const request = ref<ConfirmRequest | null>(initial);
  const accepted: number[] = [];
  const dismissed: number[] = [];
  const root = new Element('root');
  const app = renderer.createApp({
    render: () =>
      h(ConfirmDialog, {
        request: request.value,
        onAccept: () => accepted.push(1),
        onDismiss: () => dismissed.push(1),
      }),
  });
  app.mount(root);
  const find = (match: (node: Host) => boolean) => descendants(root).find(match)!;
  return {
    request,
    accepted,
    dismissed,
    async settle() {
      await nextTick();
      await nextTick();
    },
    dialog: () => find((node) => String(node.props.class ?? '').includes('confirm-dialog')),
    button: (name: string) => find((node) => String(node.props.class ?? '').includes(name)),
    nodes: () => descendants(root),
    text: () => descendants(root).map((node) => node.text).join(' '),
    unmount() {
      app.unmount();
    },
  };
}

function click(target: unknown = {}) {
  return {
    target,
    currentTarget: target,
    preventDefault() {},
    stopPropagation() {},
  };
}

test('confirm dialog shows modal content and keeps Cancel as the first focus', async () => {
  const confirm: ConfirmRequest = { title: 'Delete message #1?', confirmLabel: 'Delete', danger: true };
  const view = mountDialog(null);
  try {
    await view.settle();
    const dialog = view.dialog();
    // Nothing is shown before a question exists.
    assert.equal(dialog.shown, 0);
    assert.equal(dialog.open, false);

    view.request.value = confirm;
    await view.settle();
    assert.equal(dialog.shown, 1);
    assert.equal(dialog.open, true);
    assert.equal(dialog.props.role, 'alertdialog');
    assert.equal(view.text().includes('Delete message #1?'), true);
    // Focus lands on Cancel, not on the destructive button.
    const cancel = view.button('secondary-button');
    const accept = view.button('confirm-accept');
    assert.equal(cancel.focused, 1);
    assert.equal(accept.focused, 0);
    assert.equal(accept.props.disabled, false);
  } finally {
    view.unmount();
  }
});

test('confirm dialog reports the answer and closes when the question is cleared', async () => {
  const view = mountDialog({ title: 'Replace the Block?', confirmLabel: 'Replace', danger: true });
  try {
    await view.settle();
    const dialog = view.dialog();
    assert.equal(dialog.shown, 1);

    const accept = view.button('confirm-accept');
    (accept.props.onClick as (event: unknown) => void)(click());
    assert.deepEqual(view.accepted, [1]);
    assert.deepEqual(view.dismissed, []);

    // The owner clears the question while the promise settles.
    view.request.value = null;
    await view.settle();
    assert.equal(dialog.open, false);
    assert.equal(dialog.closed, 1);
    assert.deepEqual(view.accepted, [1]);
  } finally {
    view.unmount();
  }
});

test('confirm dialog cancels from Cancel, the backdrop and Escape without closing the panel', async () => {
  const view = mountDialog({ title: 'Clear all of recent?', confirmLabel: 'Clear', danger: true });
  try {
    await view.settle();
    const dialog = view.dialog();

    (view.button('secondary-button').props.onClick as (event: unknown) => void)(click());
    assert.deepEqual(view.dismissed, [1]);

    (dialog.props.onClick as (event: unknown) => void)(click());
    assert.deepEqual(view.dismissed, [1, 1]);

    // Escape answers the dialog only, so the panel behind it stays open.
    let stopped = 0;
    let prevented = 0;
    (dialog.props.onKeydown as (event: unknown) => void)({
      key: 'Escape',
      isComposing: false,
      preventDefault: () => {
        prevented += 1;
      },
      stopPropagation: () => {
        stopped += 1;
      },
    });
    assert.deepEqual(view.dismissed, [1, 1, 1]);
    assert.equal(stopped, 1);
    assert.equal(prevented, 1);

    // Other keys and input composition are left alone.
    (dialog.props.onKeydown as (event: unknown) => void)({
      key: 'Enter',
      isComposing: false,
      preventDefault() {},
      stopPropagation() {},
    });
    (dialog.props.onKeydown as (event: unknown) => void)({
      key: 'Escape',
      isComposing: true,
      preventDefault() {},
      stopPropagation() {},
    });
    assert.deepEqual(view.dismissed, [1, 1, 1]);

    // The native cancel event never closes the dialog behind the owner's back.
    let nativePrevented = 0;
    (dialog.props.onCancel as (event: unknown) => void)({
      preventDefault: () => {
        nativePrevented += 1;
      },
    });
    assert.equal(nativePrevented, 1);
    assert.deepEqual(view.dismissed, [1, 1, 1, 1]);
  } finally {
    view.unmount();
  }
});

test('confirm dialog follows a confirmDisabled guard while it is open', async () => {
  const online = ref(true);
  const view = mountDialog({
    title: 'Disable sandbox for this Agent?',
    message: 'New tools will run with the host user permissions.',
    confirmLabel: 'Disable sandbox',
    danger: true,
    confirmDisabled: () => !online.value,
  });
  try {
    await view.settle();
    const accept = view.button('confirm-accept');
    assert.equal(accept.props.disabled, false);
    assert.equal(view.text().includes('New tools will run with the host user permissions.'), true);

    online.value = false;
    await view.settle();
    assert.equal(view.button('confirm-accept').props.disabled, true);

    online.value = true;
    await view.settle();
    assert.equal(view.button('confirm-accept').props.disabled, false);
  } finally {
    view.unmount();
  }
});

test('an acknowledging dialog has no cancel choice and focuses its only button', async () => {
  const view = mountDialog({
    title: 'Idle Agent needs a newer Margatroid',
    message: 'Update the host to open this Agent.',
    confirmLabel: 'Close',
    cancelable: false,
  });
  try {
    await view.settle();
    assert.equal(
      view.nodes().some((node) => String(node.props.class ?? '').includes('secondary-button')),
      false,
    );
    const accept = view.button('confirm-accept');
    assert.equal(accept.focused, 1);
    assert.equal(view.text().includes('Update the host to open this Agent.'), true);
    (accept.props.onClick as (event: unknown) => void)(click());
    assert.deepEqual(view.accepted, [1]);
  } finally {
    view.unmount();
  }
});

test('unmounting the panel closes its open confirmation', async () => {  const view = mountDialog({ title: 'Discard this context draft?', confirmLabel: 'Discard', danger: true });
  await view.settle();
  const dialog = view.dialog();
  assert.equal(dialog.open, true);
  view.unmount();
  assert.equal(dialog.open, false);
  assert.equal(dialog.closed, 1);
});
