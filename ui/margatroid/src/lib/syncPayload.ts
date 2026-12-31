import { t } from '@/i18n';
import type { ConversationEntry } from '@/stores/workbench';
import { isRecord } from '@/types/protocol';

export interface DriverRetryState {
  attempt: number | null;
  total: number | null;
  delay_ms: number | null;
}

export interface DriverErrorNotice {
  message: string;
  code: string | null;
  /** Host inference request id, when the failure came from one inference. */
  request_id: string | null;
}

export interface DriverErrorNotification extends DriverErrorNotice {
  id: string;
  timestamp: number;
}

function finiteNumber(value: unknown): number | null {
  return typeof value === 'number' && Number.isFinite(value) ? value : null;
}

/** Reads the Driver-defined phase. It never stands in for Agent lifecycle status. */
export function driverPhase(value: unknown): string | null {
  if (!isRecord(value) || typeof value.phase !== 'string') return null;
  return value.phase;
}

export function driverRetry(value: unknown): DriverRetryState | null {
  if (driverPhase(value) !== 'retry' || !isRecord(value)) return null;
  return {
    attempt: finiteNumber(value.attempt),
    total: finiteNumber(value.total),
    delay_ms: finiteNumber(value.delay_ms),
  };
}

function retryLabel(retry: DriverRetryState): string {
  return retry.attempt !== null && retry.total !== null
    ? t('Retrying {attempt}/{total}', { attempt: retry.attempt, total: retry.total })
    : t('Retrying');
}

export function syncPayloadLabel(value: unknown): string {
  const phase = driverPhase(value);
  if (!phase || phase === 'idle') return '';
  if (phase === 'inference') return t('Generating…');
  if (phase === 'toolcall') return t('Running tools…');
  if (phase === 'compact') return t('Compacting context…');
  if (phase === 'failed') return t('Driver failed');
  if (phase === 'retry') {
    const retry = driverRetry(value);
    if (!retry) return t('Retrying…');
    const status = retryLabel(retry);
    return retry.delay_ms === null
      ? status
      : t('{status} · {seconds}s', { status, seconds: Math.round(retry.delay_ms / 100) / 10 });
  }
  return phase;
}

/** Only fill a gap in the transcript. A completed tool group belongs to the
 * previous inference, not the next one waiting for its first chunk. */
export function conversationStatus(
  value: unknown,
  activeTurn: boolean,
  last?: ConversationEntry,
): string {
  const phase = driverPhase(value);
  if (phase === 'compact') return t('Compacting');
  if (phase === 'failed' || phase === 'idle') return '';
  const retry = driverRetry(value);
  if (retry) return retryLabel(retry);
  // A running Driver without an active turn is idle; do not leave a stale
  // Processing row behind after a failed generation or a finished turn.
  if (!activeTurn) return '';
  if (last?.role === 'assistant') {
    if (last.toolCalls.length) {
      if (phase === 'toolcall' || last.toolCalls.some((call) => !last.toolResults?.has(call.id)))
        return '';
    } else if (last.thinking || last.content) {
      return '';
    }
  }
  return t('Processing');
}

export function syncPayloadFailed(value: unknown): boolean {
  return driverPhase(value) === 'failed';
}

/** Keep the Driver's original error message; presentation stays plain text. */
export function driverErrorNotice(value: unknown): DriverErrorNotice | null {
  if (!isRecord(value) || value.type !== 'error') return null;
  const message =
    typeof value.message === 'string' && value.message.trim()
      ? value.message
      : t('The Driver reported an error without a message.');
  const code = typeof value.code === 'string' && value.code.trim() ? value.code : null;
  const requestId =
    typeof value.request_id === 'string' && value.request_id.trim() ? value.request_id : null;
  return { message, code, request_id: requestId };
}

export function driverErrorNotifications(
  notifications: readonly { id: string; timestamp: number; value: unknown }[],
): DriverErrorNotification[] {
  return notifications.flatMap((notification) => {
    const notice = driverErrorNotice(notification.value);
    return notice ? [{ id: notification.id, timestamp: notification.timestamp, ...notice }] : [];
  });
}
