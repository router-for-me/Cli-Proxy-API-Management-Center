/**
 * Loads recorded quota history and refreshes it while the page is open.
 *
 * Responses from an older request or an earlier connection session are
 * dropped, matching the quota cards' session isolation. When an enabled
 * forecast account has no samples in the primary window (for example an idle
 * Antigravity credential under single-account mode), an optional one-shot
 * backfill reads the earlier retention slice and carries forward its latest
 * sample across subsequent refreshes.
 */

import { useCallback, useEffect, useRef, useState } from 'react';
import { quotaHistoryApi, type QuotaHistory } from '@/services/api/quotaHistory';
import { useQuotaStore } from '@/stores';
import { carryForwardMissingAccounts } from './manualQuotaCache';

const AUTO_REFRESH_MS = 5 * 60 * 1000;

export type QuotaHistoryBackfill = {
  /** Earliest timestamp to read when `hasMissing` returns true. */
  fromMs: number;
  /** Checks whether any enabled forecast account still lacks weekly samples. */
  hasMissing: (history: QuotaHistory) => boolean;
};

export type QuotaHistoryState = {
  history: QuotaHistory | null;
  loading: boolean;
  error: string;
  /** The backend has no history endpoint (an official build). */
  unsupported: boolean;
};

const INITIAL_STATE: QuotaHistoryState = {
  history: null,
  loading: true,
  error: '',
  unsupported: false,
};

const statusOf = (error: unknown): number | undefined =>
  typeof error === 'object' && error !== null && 'status' in error
    ? (error as { status?: number }).status
    : undefined;

export function useQuotaHistory(
  fromMs: number,
  enabled: boolean,
  refreshKey: number,
  backfill?: QuotaHistoryBackfill
): QuotaHistoryState {
  const generation = useQuotaStore((state) => state.cacheGeneration);
  const [state, setState] = useState<QuotaHistoryState>(INITIAL_STATE);
  const requestRef = useRef(0);
  const backfillRequestRef = useRef(0);
  const checkedRangeRef = useRef('');
  const carriedHistoryRef = useRef<QuotaHistory | null>(null);

  const load = useCallback(async () => {
    const requestId = ++requestRef.current;
    const isCurrent = () =>
      requestId === requestRef.current && generation === useQuotaStore.getState().cacheGeneration;
    setState((previous) => ({ ...previous, loading: true }));
    try {
      const recent = await quotaHistoryApi.get(fromMs, Date.now());
      if (!isCurrent()) return;
      const carried = carriedHistoryRef.current;
      const history =
        carried && recent.enabled ? carryForwardMissingAccounts(recent, carried) : recent;
      setState({ history, loading: false, error: '', unsupported: false });
    } catch (error: unknown) {
      if (!isCurrent()) return;
      const status = statusOf(error);
      setState({
        history: null,
        loading: false,
        error: error instanceof Error ? error.message : String(error),
        unsupported: status === 404,
      });
    }
  }, [fromMs, generation]);

  useEffect(() => {
    checkedRangeRef.current = '';
    carriedHistoryRef.current = null;
    backfillRequestRef.current += 1;
    if (!enabled) {
      requestRef.current += 1;
      setState(INITIAL_STATE);
      return;
    }
    void load();
    const timer = window.setInterval(() => void load(), AUTO_REFRESH_MS);
    return () => {
      window.clearInterval(timer);
      requestRef.current += 1;
      backfillRequestRef.current += 1;
    };
  }, [enabled, load, refreshKey]);

  const backfillFromMs = backfill?.fromMs ?? fromMs;
  const hasMissing = backfill?.hasMissing;

  useEffect(() => {
    if (!enabled || state.loading || !state.history?.enabled) return;
    if (!hasMissing || backfillFromMs >= fromMs) return;
    if (!hasMissing(state.history)) return;
    const rangeKey = `${generation}|${refreshKey}|${backfillFromMs}|${fromMs}`;
    if (checkedRangeRef.current === rangeKey) return;
    checkedRangeRef.current = rangeKey;

    const requestId = ++backfillRequestRef.current;
    const isCurrent = () =>
      requestId === backfillRequestRef.current &&
      generation === useQuotaStore.getState().cacheGeneration;

    void quotaHistoryApi
      .get(backfillFromMs, fromMs)
      .then((older) => {
        if (!isCurrent() || !older.enabled) return;
        carriedHistoryRef.current = older;
        setState((previous) => {
          if (!previous.history?.enabled) return previous;
          const merged = carryForwardMissingAccounts(previous.history, older);
          return merged === previous.history ? previous : { ...previous, history: merged };
        });
      })
      .catch(() => {
        // Keep the primary history if the older slice fails.
      });
  }, [
    backfillFromMs,
    enabled,
    fromMs,
    generation,
    hasMissing,
    refreshKey,
    state.history,
    state.loading,
  ]);

  return state;
}
