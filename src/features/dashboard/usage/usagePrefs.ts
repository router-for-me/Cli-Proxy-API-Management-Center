import { useCallback } from 'react';
import { useLocalStorage } from '@/hooks/useLocalStorage';
import type { UsageGroupBy } from '@/services/api';

export interface UsagePrefs {
  days: number;
  groupBy: UsageGroupBy;
  metric: 'tokens' | 'cost';
  view: 'model' | 'day';
}

export const DEFAULT_USAGE_PREFS: UsagePrefs = {
  days: 30,
  groupBy: 'model',
  metric: 'tokens',
  view: 'model',
};

export function useUsagePrefs() {
  const [stored, setStored] = useLocalStorage<UsagePrefs>(
    'cli-proxy-dashboard-usage-prefs-v2',
    DEFAULT_USAGE_PREFS
  );
  const prefs: UsagePrefs = { ...DEFAULT_USAGE_PREFS, ...stored };
  const update = useCallback(
    (patch: Partial<UsagePrefs>) => setStored((current) => ({ ...current, ...patch })),
    [setStored]
  );
  return [prefs, update] as const;
}
