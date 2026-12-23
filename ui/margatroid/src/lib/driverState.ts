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
  request_id: string | null;
  details: unknown;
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
    ? `Retrying ${retry.attempt}/${retry.total}`
    : 'Retrying';
}

export function driverStateLabel(value: unknown): string {
  const phase = driverPhase(value);
  if (!phase || phase === 'idle') return '';
  if (phase === 'inference') return 'Generating…';
  if (phase === 'toolcall') return 'Running tools…';
  if (phase === 'compact') return 'Compacting context…';
  if (phase === 'failed') return 'Driver failed';
  if (phase === 'retry') {
    const retry = driverRetry(value);
    if (!retry) return 'Retrying…';
    const delay = retry.delay_ms !== null ? ` · ${Math.round(retry.delay_ms / 100) / 10}s` : '';
    return retryLabel(retry) + delay;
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
  if (phase === 'compact') return 'Compacting';
  if (phase === 'failed' || phase === 'idle') return '';
  const retry = driverRetry(value);
  if (retry) return retryLabel(retry);
  if (!activeTurn && phase !== 'inference' && phase !== 'toolcall') return '';
  if (last?.role === 'assistant') {
    if (last.toolCalls.length) {
      if (phase === 'toolcall' || last.toolCalls.some((call) => !last.toolResults?.has(call.id)))
        return '';
    } else if (last.thinking || last.content) {
      return '';
    }
  }
  return 'Processing';
}

export function driverStateFailed(value: unknown): boolean {
  return driverPhase(value) === 'failed';
}

export function driverErrorNotice(value: unknown): DriverErrorNotice | null {
  if (!isRecord(value) || value.type !== 'error' || typeof value.message !== 'string') return null;
  return {
    message: value.message,
    code: typeof value.code === 'string' ? value.code : null,
    request_id: typeof value.request_id === 'string' ? value.request_id : null,
    details: value.details,
  };
}
