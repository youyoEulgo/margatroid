import { getCurrentScope, onScopeDispose, ref, type Ref } from 'vue';

/** One in-page confirmation. Callers pass strings that are already localized. */
export interface ConfirmRequest {
  /** Question shown as the dialog heading. */
  title: string;
  /** Optional supporting text below the heading. */
  message?: string;
  /** Label of the confirming button; the cancel button always reads Cancel. */
  confirmLabel: string;
  /** Style the confirming button as a destructive action. */
  danger?: boolean;
  /**
   * Report a problem instead of offering a choice: the dialog then shows only
   * the confirming button, which acknowledges the message.
   */
  cancelable?: boolean;
  /** Read while the dialog is open, e.g. to disable confirming after a disconnect. */
  confirmDisabled?: () => boolean;
}

export interface ConfirmController {
  /** Question on screen, or null while no confirmation is pending. */
  request: Ref<ConfirmRequest | null>;
  /** Resolves true only when the user confirms the question that is on screen. */
  ask(request: ConfirmRequest): Promise<boolean>;
  accept(): void;
  dismiss(): void;
}

/**
 * Keeps one confirmation pending at a time. Asking again while a question is
 * open answers false instead of replacing it, so a late click can never confirm
 * a different question, and unmounting the owner dismisses what it asked.
 */
export function useConfirm(): ConfirmController {
  const request = ref<ConfirmRequest | null>(null);
  let settle: ((accepted: boolean) => void) | null = null;

  function finish(accepted: boolean) {
    const answer = settle;
    settle = null;
    request.value = null;
    answer?.(accepted);
  }

  if (getCurrentScope())
    onScopeDispose(() => {
      finish(false);
    });

  return {
    request,
    ask(next) {
      if (settle) return Promise.resolve(false);
      request.value = next;
      return new Promise<boolean>((resolve) => {
        settle = resolve;
      });
    },
    accept: () => {
      finish(true);
    },
    dismiss: () => {
      finish(false);
    },
  };
}

/** Reads the state a question describes, or null when it cannot be read. */
function describe(read: () => unknown): unknown[] | null {
  try {
    const value = read();
    if (Array.isArray(value)) return [...value];
    return [value];
  } catch {
    return null;
  }
}

function sameState(before: unknown[], after: unknown[]): boolean {
  return before.length === after.length && before.every((item, index) => Object.is(item, after[index]));
}

/**
 * Asks a question and then verifies that the state it described is still
 * current. Anything that changes while the dialog is open - a switched Agent, a
 * reloaded Block, another draft, a newer revision - drops the action instead of
 * applying it to that different target.
 */
export async function confirmCurrent(
  ask: (request: ConfirmRequest) => Promise<boolean>,
  request: ConfirmRequest,
  described: () => unknown,
): Promise<boolean> {
  const before = describe(described);
  if (!before) return false;
  if (!(await ask(request))) return false;
  const after = describe(described);
  return after !== null && sameState(before, after);
}
