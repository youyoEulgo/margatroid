import { locale, t } from '@/i18n';

const formatters = new Map<string, Intl.DateTimeFormat>();

function formatter(seconds: boolean): Intl.DateTimeFormat {
  const key = `${locale.value}:${seconds}`;
  let value = formatters.get(key);
  if (!value) {
    value = new Intl.DateTimeFormat(locale.value, {
      hour: '2-digit',
      minute: '2-digit',
      ...(seconds ? { second: '2-digit' as const } : {}),
    });
    formatters.set(key, value);
  }
  return value;
}

export function formatRecordTime(timestamp: number, seconds = false): string {
  if (
    !Number.isFinite(timestamp) ||
    timestamp <= 0 ||
    !Number.isFinite(new Date(timestamp).getTime())
  )
    return t('Time unavailable');
  return formatter(seconds).format(timestamp);
}
