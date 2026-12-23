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
    const progress =
      retry.attempt !== null && retry.total !== null
        ? ` ${retry.attempt}/${retry.total}`
        : '';
    const delay = retry.delay_ms !== null ? ` · ${Math.round(retry.delay_ms / 100) / 10}s` : '';
    return `Retrying${progress}${delay}`;
  }
  return phase;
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
