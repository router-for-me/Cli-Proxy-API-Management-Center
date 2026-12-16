import { expect, test } from 'bun:test';
import { parseGoogleUltraGroup } from '@/features/quota/providers/googleUltra/data';
import { resolveQuotaProviderType } from '@/features/quota/logic';
import { buildTimelineLanes, laneHasWindow } from '@/features/quota/quotaTimelineModel';

test('SIWG uses its built-in quota adapter unless disabled', () => {
  const file = { name: 'fixture.json', type: 'google-ultra', supportsQuota: true };
  expect(resolveQuotaProviderType(file)).toBe('google-ultra');
  expect(resolveQuotaProviderType({ ...file, disabled: true })).toBeNull();
});

test('uses the shared remaining percentage and reset instead of per-model usage', () => {
  const resetTime = '2026-12-09T08:00:00Z';
  const group = parseGoogleUltraGroup({
    remainingPercentage: 99.9,
    resetTime,
    modelUsages: [{ modelId: 'example', usedPercentage: 0.1 }],
  });
  expect(group?.buckets).toHaveLength(1);
  expect(group?.buckets[0]?.remainingFraction).toBeCloseTo(0.999);
  expect(group?.buckets[0]?.resetAtMs).toBe(Date.parse(resetTime));
});

test('handles snake case, explicit zero and omitted proto3 zero', () => {
  const reset_time = '2026-12-09T08:00:00Z';
  const group = parseGoogleUltraGroup({ remaining_percentage: 42, reset_time });
  expect(group?.buckets[0]?.remainingFraction).toBe(0.42);
  expect(group?.buckets[0]?.resetTime).toBe(reset_time);
  for (const body of [{ remainingPercentage: 0 }, { resetTime: reset_time }]) {
    expect(parseGoogleUltraGroup(body)?.buckets[0]?.remainingFraction).toBe(0);
  }
});

test('SIWG quota resets do not appear on the timeline', () => {
  const group = parseGoogleUltraGroup({ resetTime: '2026-12-09T08:00:00Z' });
  const quota = { status: 'success', groups: [group] };
  const lanes = buildTimelineLanes({
    name: 'fixture',
    displayName: 'fixture',
    provider: 'google-ultra',
    quota,
  });
  expect(lanes.some(laneHasWindow)).toBe(false);
});

test('missing or malformed items do not report a depleted quota', () => {
  for (const body of [
    null,
    {},
    { quotaItems: [{ type: 'TOKENS' }] },
    { resetTime: 'invalid' },
    { resetTime: '2026' },
    { remainingPercentage: null },
    { remainingPercentage: '0', resetTime: '2026-12-09T08:00:00Z' },
    { remainingPercentage: -1 },
    { remainingPercentage: 101 },
  ])
    expect(parseGoogleUltraGroup(body)).toBeNull();
});
