import { useCallback, useEffect, useRef, useState } from 'react';
import { usageHistoryApi, type UsageGroupBy, type UsageSummary } from '@/services/api';
import { useAuthStore } from '@/stores';

export type UsageHistoryStatus = 'loading' | 'ready' | 'disabled' | 'error';

export interface UsageHistoryState {
  status: UsageHistoryStatus;
  summary: UsageSummary | null;
  /** Bumps on every load that brings new data, so charts can replay their reveal. */
  revision: number;
  refresh: (options?: { animate?: boolean }) => Promise<void>;
}

const AUTO_REFRESH_MS = 60 * 1000;

const viewerTimeZone = (): string => {
  try {
    return Intl.DateTimeFormat().resolvedOptions().timeZone || '';
  } catch {
    return '';
  }
};

/**
 * useUsageHistory loads persisted token usage for the dashboard and refreshes it
 * every minute while the page is visible.
 */
export function useUsageHistory(days: number, groupBy: UsageGroupBy): UsageHistoryState {
  const connected = useAuthStore((state) => state.connectionStatus === 'connected');
  const apiBase = useAuthStore((state) => state.apiBase);
  const [status, setStatus] = useState<UsageHistoryStatus>('loading');
  const [summary, setSummary] = useState<UsageSummary | null>(null);
  const [revision, setRevision] = useState(0);
  const requestSeq = useRef(0);

  const refresh = useCallback(
    async (options?: { animate?: boolean }) => {
      if (!connected) return;
      const seq = ++requestSeq.current;
      try {
        const result = await usageHistoryApi.getHistory({
          days,
          groupBy,
          timeZone: viewerTimeZone(),
        });
        // Ignore responses that a newer request (or a connection switch) superseded.
        if (seq !== requestSeq.current) return;
        if (!result.enabled || !result.summary) {
          setStatus('disabled');
          setSummary(null);
          return;
        }
        setSummary(result.summary);
        setStatus('ready');
        if (options?.animate !== false) setRevision((value) => value + 1);
      } catch {
        if (seq !== requestSeq.current) return;
        setStatus((current) => (current === 'ready' ? current : 'error'));
      }
    },
    [connected, days, groupBy]
  );

  useEffect(() => {
    requestSeq.current += 1;
    setSummary(null);
    setStatus('loading');
  }, [apiBase]);

  useEffect(() => {
    void refresh();
  }, [refresh]);

  useEffect(() => {
    if (!connected) return;
    const timer = window.setInterval(() => {
      if (!document.hidden) void refresh({ animate: false });
    }, AUTO_REFRESH_MS);
    return () => window.clearInterval(timer);
  }, [connected, refresh]);

  return { status, summary, revision, refresh };
}
