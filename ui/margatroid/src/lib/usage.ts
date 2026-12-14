import type { AgentTokenUsage } from '@/types/protocol';

export interface UsageMetric {
  label: string;
  value: string;
  title: string;
}

export function formatTokenCount(value: bigint): string {
  return value.toLocaleString();
}

export function compactTokenNumber(value: number | bigint): string {
  const amount =
    typeof value === 'bigint'
      ? value
      : Number.isFinite(value) && value > 0
        ? BigInt(Math.trunc(value))
        : 0n;
  const units = [
    { threshold: 1_000_000_000_000n, suffix: 't' },
    { threshold: 1_000_000_000n, suffix: 'b' },
    { threshold: 1_000_000n, suffix: 'm' },
    { threshold: 1_000n, suffix: 'k' },
  ];
  const unit = units.find(({ threshold }) => amount >= threshold);
  if (!unit) return amount.toString();
  const tenths = (amount * 10n + unit.threshold / 2n) / unit.threshold;
  if (tenths >= 1000n) return `${(amount + unit.threshold / 2n) / unit.threshold}${unit.suffix}`;
  const whole = tenths / 10n;
  const fraction = tenths % 10n;
  return fraction === 0n ? `${whole}${unit.suffix}` : `${whole}.${fraction}${unit.suffix}`;
}

export function cacheHitRate(
  hitTokens: bigint,
  reportedInputTokens: bigint,
): { known: boolean; value: string; title: string } {
  if (reportedInputTokens === 0n)
    return {
      known: false,
      value: 'Unknown',
      title: 'Cache hit rate: unknown (no reported cache-input tokens)',
    };
  const basisPoints = Number((hitTokens * 10000n) / reportedInputTokens);
  const percent = basisPoints / 100;
  return {
    known: true,
    value: `${percent.toFixed(1)}%`,
    title: `Cache hit rate: ${percent.toFixed(2)}% (${formatTokenCount(hitTokens)} / ${formatTokenCount(reportedInputTokens)})`,
  };
}

export function usageMetrics(usage: AgentTokenUsage): UsageMetric[] {
  const hitRate = cacheHitRate(usage.cache_hit_tokens, usage.cache_reported_input_tokens);
  return [
    {
      label: 'In',
      value: compactTokenNumber(usage.input_tokens),
      title: `Lifetime input tokens: ${formatTokenCount(usage.input_tokens)}`,
    },
    {
      label: 'Out',
      value: compactTokenNumber(usage.output_tokens),
      title: `Lifetime output tokens: ${formatTokenCount(usage.output_tokens)}`,
    },
    {
      label: 'Cached',
      value: compactTokenNumber(usage.cache_hit_tokens),
      title: `Lifetime cache-hit tokens: ${formatTokenCount(usage.cache_hit_tokens)}`,
    },
    { label: 'Hit', value: hitRate.value, title: hitRate.title },
    {
      label: 'Calls',
      value: compactTokenNumber(usage.inference_count),
      title: `Lifetime inference count: ${formatTokenCount(usage.inference_count)}`,
    },
  ];
}
