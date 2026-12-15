/**
 * Dashboard data (fork): credentials (traffic, status, quota headers), inline
 * API-key usage, the routing strategy and the latest recorded quota samples.
 * Credentials refresh every 30 seconds while the page is open.
 */

import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { useProviderRecentRequests } from '@/components/providers/hooks/useProviderRecentRequests';
import {
  MAX_HISTORY_LOOKBACK_DAYS,
  carryForwardMissingAccounts,
  mergeQuotaHistoryWithSnapshots,
} from '@/features/quota/forecast/manualQuotaCache';
import { hasUnrecordedForecastAccount } from '@/features/quota/forecast/pools';
import { useInterval } from '@/hooks/useInterval';
import { useNow } from '@/hooks/useNow';
import { authFilesApi } from '@/services/api';
import { quotaHistoryApi, type QuotaHistory } from '@/services/api/quotaHistory';
import { useAuthStore, useConfigStore, useQuotaStore } from '@/stores';
import type { AuthFileItem } from '@/types/authFile';
import { DAY_MS, HOUR_MS } from '@/utils/time/durations';
import { parseTimestampMs } from '@/utils/timestamp';
import { buildTraffic, credentialProvider, type TrafficSource } from './model';

const CREDENTIALS_REFRESH_MS = 30_000;
const HISTORY_REFRESH_MS = 5 * 60_000;
/** Enough history to hold each active window's newest sample (the collector polls every 10 minutes). */
const HISTORY_LOOKBACK_MS = 2 * HOUR_MS;
const HISTORY_BACKFILL_MS = MAX_HISTORY_LOOKBACK_DAYS * DAY_MS;

type Credentials = { files: AuthFileItem[]; serverNowMs: number };

/** `api-key-usage` keys look like `<baseUrl>|<apiKey>`. */
const apiKeyOf = (compositeKey: string): string => {
  const separator = compositeKey.indexOf('|');
  return separator < 0 ? '' : compositeKey.slice(separator + 1).trim();
};

export function useProxDashboard() {
  const connectionStatus = useAuthStore((state) => state.connectionStatus);
  const connected = connectionStatus === 'connected';
  const cacheGeneration = useQuotaStore((state) => state.cacheGeneration);
  const manualQuotaSnapshots = useQuotaStore((state) => state.manualQuotaSnapshots);
  const config = useConfigStore((state) => state.config);
  const fetchConfig = useConfigStore((state) => state.fetchConfig);
  const { usageByProvider, refreshRecentRequests } = useProviderRecentRequests({
    enabled: connected,
  });
  const [credentials, setCredentials] = useState<Credentials | null>(null);
  const [history, setHistory] = useState<QuotaHistory | null>(null);
  const [backfillEpoch, setBackfillEpoch] = useState(0);
  const historyRequestRef = useRef(0);
  const backfillRequestRef = useRef(0);
  const backfilledKeyRef = useRef('');
  const carriedHistoryRef = useRef<QuotaHistory | null>(null);
  const now = useNow();

  const loadCredentials = useCallback(async () => {
    if (!connected) return;
    const generation = cacheGeneration;
    try {
      const response = await authFilesApi.list();
      if (generation !== useQuotaStore.getState().cacheGeneration) return;
      const observed = parseTimestampMs(response.observedAt);
      setCredentials({
        files: response.files,
        serverNowMs: Number.isFinite(observed) ? observed : Date.now(),
      });
    } catch {
      // Keep the last good snapshot; the next tick retries.
    }
  }, [cacheGeneration, connected]);

  const loadHistory = useCallback(async () => {
    if (!connected) return;
    const requestId = ++historyRequestRef.current;
    const generation = cacheGeneration;
    try {
      const fetchNow = Date.now();
      const recent = await quotaHistoryApi.get(fetchNow - HISTORY_LOOKBACK_MS, fetchNow);
      if (
        requestId !== historyRequestRef.current ||
        generation !== useQuotaStore.getState().cacheGeneration
      ) {
        return;
      }
      const carried = carriedHistoryRef.current;
      setHistory(carried && recent.enabled ? carryForwardMissingAccounts(recent, carried) : recent);
    } catch {
      if (
        requestId !== historyRequestRef.current ||
        generation !== useQuotaStore.getState().cacheGeneration
      ) {
        return;
      }
      // Official backends have no history endpoint; quota headers still fill the rows.
      setHistory(null);
    }
  }, [cacheGeneration, connected]);

  useEffect(() => {
    backfilledKeyRef.current = '';
    carriedHistoryRef.current = null;
    historyRequestRef.current += 1;
    backfillRequestRef.current += 1;
    if (!connected) {
      setCredentials(null);
      setHistory(null);
      return;
    }
    void fetchConfig().catch(() => undefined);
    void loadCredentials();
    void loadHistory();
  }, [cacheGeneration, connected, fetchConfig, loadCredentials, loadHistory]);

  // Idle accounts under single-account policies (e.g. Antigravity) are not polled
  // every 10 minutes, so carry forward their latest retained sample once when absent
  // from the 2-hour lookback.
  useEffect(() => {
    if (!connected || !history?.enabled || !credentials?.files.length) return;
    const missing = hasUnrecordedForecastAccount(
      history,
      credentials.files.map((file) => ({ provider: credentialProvider(file), file }))
    );
    if (!missing) return;
    const key = `${cacheGeneration}|${backfillEpoch}`;
    if (backfilledKeyRef.current === key) return;
    backfilledKeyRef.current = key;

    const requestId = ++backfillRequestRef.current;
    const generation = cacheGeneration;
    const fetchNow = Date.now();
    void quotaHistoryApi
      .get(fetchNow - HISTORY_BACKFILL_MS, fetchNow - HISTORY_LOOKBACK_MS)
      .then((older) => {
        if (
          requestId !== backfillRequestRef.current ||
          generation !== useQuotaStore.getState().cacheGeneration ||
          !older.enabled
        ) {
          return;
        }
        carriedHistoryRef.current = older;
        setHistory((previous) => {
          if (!previous?.enabled) return previous;
          return carryForwardMissingAccounts(previous, older);
        });
      })
      .catch(() => {
        // Keep the 2-hour history if the backfill fails.
      });
  }, [backfillEpoch, cacheGeneration, connected, credentials, history]);

  useInterval(() => void loadCredentials(), connected ? CREDENTIALS_REFRESH_MS : null);
  useInterval(() => void loadHistory(), connected ? HISTORY_REFRESH_MS : null);

  const refresh = useCallback(async () => {
    if (!connected) return;
    backfilledKeyRef.current = '';
    carriedHistoryRef.current = null;
    setBackfillEpoch((epoch) => epoch + 1);
    await Promise.allSettled([
      fetchConfig(true),
      loadCredentials(),
      loadHistory(),
      refreshRecentRequests(),
    ]);
  }, [connected, fetchConfig, loadCredentials, loadHistory, refreshRecentRequests]);

  const effectiveHistory = useMemo(
    () => mergeQuotaHistoryWithSnapshots(history, manualQuotaSnapshots, now),
    [history, manualQuotaSnapshots, now]
  );

  const traffic = useMemo(() => {
    const sources: TrafficSource[] = [];
    const usageKeys = new Set<string>();
    usageByProvider.forEach((entries, provider) => {
      entries.forEach((entry, compositeKey) => {
        const apiKey = apiKeyOf(compositeKey);
        if (apiKey) usageKeys.add(apiKey);
        sources.push({ provider, buckets: entry.recentRequests });
      });
    });
    (credentials?.files ?? []).forEach((file) => {
      // API-key credentials already counted through api-key-usage.
      const accountType = String(file['account_type'] ?? '')
        .trim()
        .toLowerCase();
      const account = String(file['account'] ?? '').trim();
      if (accountType === 'api_key' && account && usageKeys.has(account)) return;
      sources.push({
        provider: credentialProvider(file),
        buckets: file.recentRequests ?? [],
      });
    });
    return buildTraffic(sources, credentials?.serverNowMs ?? now);
  }, [usageByProvider, credentials, now]);

  return {
    connectionStatus,
    connected,
    routingStrategy: config?.routingStrategy ?? '',
    files: credentials?.files ?? null,
    history: effectiveHistory,
    traffic,
    refresh,
  };
}
