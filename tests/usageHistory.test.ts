import { describe, expect, test } from 'bun:test';
import { normalizeUsageSummary } from '../src/services/api/usageHistory';
import {
  OTHER_GROUP_KEY,
  buildDisplayGroups,
  bucketTotals,
  cacheHitRates,
  formatShare,
  formatTokens,
  mergeModels,
  niceMax,
} from '../src/features/dashboard/usage/usageModel';

const totals = (tokens: number) => ({ tokens, sessions: 1, cost: tokens / 1000 });

const backendPayload = {
  from: 1,
  to: 2,
  group_by: 'client',
  bucket: 'day',
  totals: {
    tokens: 1205,
    uncached_input: 130,
    cache_read: 1000,
    cache_write: 0,
    output: 75,
    requests: 3,
    failed: 1,
    sessions: 2,
    cost: 1.5,
    cache_savings: 0.5,
    unpriced_tokens: 40,
  },
  groups: [
    {
      key: 'T3 Code',
      totals: totals(1165),
      share: 0.97,
      models: [{ model: 'claude-opus-5-5', tokens: 1165, requests: 2, cost: 1.2 }],
    },
    {
      key: 'Hermes',
      totals: totals(40),
      share: 0.03,
      models: [{ model: 'gpt-5', tokens: 40, requests: 1, cost: 0, unpriced: true }],
    },
  ],
  series: {
    buckets: [100, 200],
    groups: { 'T3 Code': [1165, 0], Hermes: [0, 40] },
    cost: { 'T3 Code': [1.2, 0], Hermes: [0, 0] },
    types: { input: [110, 20], cache_read: [1000, 0], cache_write: [0, 0], output: [55, 20] },
    requests: [2, 1],
  },
};

describe('normalizeUsageSummary', () => {
  test('maps backend fields to the UI model', () => {
    const summary = normalizeUsageSummary(backendPayload)!;
    expect(summary.totals.cacheRead).toBe(1000);
    expect(summary.totals.unpricedTokens).toBe(40);
    expect(summary.groups[0].totals.tokens).toBe(1165);
    expect(summary.groups[1].models[0].unpriced).toBe(true);
    expect(summary.series.types.cacheRead).toEqual([1000, 0]);
    expect(summary.series.requests).toEqual([2, 1]);
  });

  test('fills missing series with zeros so older backends still render', () => {
    const summary = normalizeUsageSummary({
      ...backendPayload,
      series: { buckets: [1, 2, 3], groups: {}, cost: {} },
    })!;
    expect(summary.series.types.output).toEqual([0, 0, 0]);
    expect(summary.series.requests).toEqual([0, 0, 0]);
  });

  test('rejects non-object payloads', () => {
    expect(normalizeUsageSummary(null)).toBeNull();
    expect(normalizeUsageSummary('nope')).toBeNull();
  });
});

describe('usage model helpers', () => {
  const summary = normalizeUsageSummary(backendPayload)!;

  test('known clients keep their slot color regardless of rank', () => {
    const groups = buildDisplayGroups(summary);
    expect(groups.find((g) => g.key === 'T3 Code')?.color).toBe('var(--usage-series-5)');
    expect(groups.find((g) => g.key === 'Hermes')?.color).toBe('var(--usage-series-3)');
  });

  test('more than eight groups fold into Other', () => {
    const many = {
      ...summary,
      groups: Array.from({ length: 10 }, (_, i) => ({
        key: `client-${i}`,
        totals: { ...summary.totals, tokens: 100 - i, sessions: 1, cost: 1 },
        share: 0.1,
        models: [],
      })),
      series: {
        ...summary.series,
        groups: Object.fromEntries(Array.from({ length: 10 }, (_, i) => [`client-${i}`, [1, 1]])),
      },
    };
    const groups = buildDisplayGroups(many);
    expect(groups).toHaveLength(8);
    const other = groups[7];
    expect(other.key).toBe(OTHER_GROUP_KEY);
    expect(other.foldedCount).toBe(3);
    expect(other.tokenSeries).toEqual([3, 3]);
    expect(new Set(groups.map((g) => g.color)).size).toBe(8);
  });

  test('bucket totals and cache hit rates', () => {
    expect(bucketTotals(summary).tokens).toEqual([1165, 40]);
    const rates = cacheHitRates(summary);
    expect(rates[0]).toBeCloseTo(1000 / 1110);
    expect(rates[1]).toBe(0);
    const idle = {
      ...summary,
      series: {
        ...summary.series,
        types: { ...summary.series.types, input: [0, 0], cacheRead: [0, 0] },
      },
    };
    expect(cacheHitRates(idle)).toEqual([null, null]);
  });

  test('mergeModels ranks by tokens and keeps the unpriced flag', () => {
    const models = mergeModels(summary);
    expect(models.map((m) => m.model)).toEqual(['claude-opus-5-5', 'gpt-5']);
    expect(models[0].leadGroup).toBe('T3 Code');
    expect(models[1].unpriced).toBe(true);
  });

  test('formatting', () => {
    expect(formatTokens(5_100_000_000)).toBe('5.1B');
    expect(formatTokens(21_400)).toBe('21.4K');
    expect(formatTokens(999)).toBe('999');
    expect(formatShare(0.0004)).toBe('<0.1%');
    expect(formatShare(0.586)).toBe('58.6%');
    expect(niceMax(870_000_000)).toBe(1_000_000_000);
    expect(niceMax(0)).toBe(1);
  });
});
