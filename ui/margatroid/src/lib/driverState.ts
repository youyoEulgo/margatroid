import type { ConversationEntry } from '@/stores/workbench';
import { isRecord } from '@/types/protocol';

export interface DriverRetryState {
  attempt: number | null;
  total: number | null;
  delay_ms: number | null;
}

export interface DriverErrorMeta {
  label: string;
  value: string;
}

export interface DriverErrorNotice {
  message: string;
  code: string | null;
  /** The host inference/request id carried at value.request_id. */
  request_id: string | null;
  /** A provider-side request id carried inside details.request_id, if any. */
  provider_request_id: string | null;
  details: unknown;
  provider_code: string | null;
  provider_type: string | null;
  http_status: number | null;
  retryable: boolean | null;
  /** A balance/quota failure, in addition to the raw provider message. */
  quota: boolean;
  title: string;
  meta: DriverErrorMeta[];
}

export interface DriverAlert extends DriverErrorNotice {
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
  return 'Processing';
}

export function driverStateFailed(value: unknown): boolean {
  return driverPhase(value) === 'failed';
}

function detailString(details: Record<string, unknown>, key: string): string | null {
  const value = details[key];
  return typeof value === 'string' && value.trim() ? value : null;
}

function quotaFailure(text: string, httpStatus: number | null): boolean {
  if (httpStatus === 402) return true;
  return /(?:insufficient[ _-]?(?:balance|quota|credits?|funds?)|(?:balance|quota|credits?)[ _-]?(?:insufficient|exhausted|exceeded|too[ _-]?low)|exceeded your current quota|credit[ _-]?balance|low[ _-]?balance|billing|payment[ _-]?required|out of credits|余额|额度|欠费)/iu.test(
    text,
  );
}

/**
 * Normalize the Assistant's one-time `value.type="error"` notification.
 * The original message is retained, while provider metadata is surfaced
 * separately so quota/balance failures are recognizable without opening logs.
 */
export function driverErrorNotice(value: unknown): DriverErrorNotice | null {
  if (!isRecord(value) || value.type !== 'error') return null;
  const details = isRecord(value.details) ? value.details : {};
  const message =
    typeof value.message === 'string' && value.message.trim()
      ? value.message
      : 'The Driver reported an error without a message.';
  const code = typeof value.code === 'string' && value.code.trim() ? value.code : null;
  const providerCode = detailString(details, 'provider_code');
  const providerType = detailString(details, 'provider_type');
  const requestId =
    typeof value.request_id === 'string' && value.request_id.trim() ? value.request_id : null;
  const providerRequestId = detailString(details, 'request_id');
  const httpStatus =
    typeof details.http_status === 'number' && Number.isFinite(details.http_status)
      ? details.http_status
      : null;
  const retryable = typeof details.retryable === 'boolean' ? details.retryable : null;
  const quota = quotaFailure(
    [code, providerCode, providerType, message].filter(Boolean).join(' '),
    httpStatus,
  );
  const title = quota
    ? 'Insufficient balance / quota exhausted'
    : code ?? providerCode ?? 'Driver error';
  const meta: DriverErrorMeta[] = [];
  if (providerCode && providerCode !== title && providerCode !== code)
    meta.push({ label: 'Provider code', value: providerCode });
  if (providerType) meta.push({ label: 'Provider type', value: providerType });
  if (httpStatus !== null) meta.push({ label: 'HTTP status', value: String(httpStatus) });
  if (retryable !== null) meta.push({ label: 'Retryable', value: String(retryable) });
  if (requestId) meta.push({ label: 'Request ID', value: requestId });
  if (providerRequestId && providerRequestId !== requestId)
    meta.push({ label: 'Provider request ID', value: providerRequestId });
  return {
    message,
    code,
    request_id: requestId,
    provider_request_id: providerRequestId,
    details: value.details !== undefined ? value.details : null,
    provider_code: providerCode,
    provider_type: providerType,
    http_status: httpStatus,
    retryable,
    quota,
    title,
    meta,
  };
}

export function driverErrorAlerts(
  notifications: readonly { id: string; timestamp: number; value: unknown }[],
): DriverAlert[] {
  return notifications.flatMap((notification) => {
    const notice = driverErrorNotice(notification.value);
    return notice
      ? [{ id: notification.id, timestamp: notification.timestamp, ...notice }]
      : [];
  });
}
