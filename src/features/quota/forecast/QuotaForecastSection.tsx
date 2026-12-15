/**
 * Pool forecast section of the quota page: controls plus one chart card per
 * provider whose quota the backend records (Claude, Codex, Antigravity Gemini).
 */

import { useCallback, useEffect, useMemo, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { getTypeLabel, type ResolvedTheme } from '@/features/authFiles/constants';
import { useNow } from '@/hooks/useNow';
import type { QuotaHistory } from '@/services/api/quotaHistory';
import { useQuotaStore } from '@/stores';
import type { QuotaFileEntry } from '../logic';
import type { QuotaTabId } from '../constants';
import { ForecastToolbar, type WeightRow } from './ForecastToolbar';
import { formatMonthDay } from './format';
import {
  PROJECTION_HORIZON_DAYS,
  addLocalDays,
  buildPoolForecast,
  forecastRange,
  startOfLocalDay,
} from './model';
import { PoolForecastCard } from './PoolForecastCard';
import {
  FORECAST_PROVIDERS,
  buildForecastPools,
  hasUnrecordedForecastAccount,
  summarizePools,
  type ForecastPool,
  type ForecastProvider,
  type PoolSummary,
} from './pools';
import type { ForecastPrefs } from './prefs';
import {
  MAX_HISTORY_LOOKBACK_DAYS,
  historyFetchFrom,
  mergeQuotaHistoryWithSnapshots,
} from './manualQuotaCache';
import { useQuotaHistory } from './useQuotaHistory';
import styles from './QuotaForecastSection.module.scss';

export type QuotaForecastSectionProps = {
  entries: QuotaFileEntry[];
  tab: QuotaTabId;
  prefs: ForecastPrefs;
  onPrefsChange: (patch: Partial<ForecastPrefs>) => void;
  /** Bumped by "Refresh all" to reload history immediately. */
  refreshKey: number;
  /** Receives every loaded history so the account rows can reuse it. */
  onHistory?: (history: QuotaHistory | null) => void;
  /** Receives each charted pool's headline figures, for the accounts list headers. */
  onPools?: (pools: Record<string, PoolSummary>) => void;
  enabled: boolean;
  /** Weekly-reset routing is active, so the projection follows its priority window. */
  priorityRouting: boolean;
  resolvedTheme: ResolvedTheme;
};

export function QuotaForecastSection(props: QuotaForecastSectionProps) {
  const { entries, tab, prefs, onPrefsChange, refreshKey, onHistory, onPools, enabled } = props;
  const { priorityRouting, resolvedTheme } = props;
  const { t, i18n } = useTranslation();
  const locale = i18n.language || 'en';
  const now = useNow();
  const today = startOfLocalDay(now);
  const [anchorDay, setAnchorDay] = useState<number | null>(null);
  const activeDay = anchorDay ?? today;

  const range = useMemo(() => forecastRange(activeDay), [activeDay]);
  const fetchFrom = useMemo(
    () => historyFetchFrom(range.from, today, prefs.burnWindowHours),
    [prefs.burnWindowHours, range.from, today]
  );
  const backfillFrom = useMemo(() => addLocalDays(today, -MAX_HISTORY_LOOKBACK_DAYS), [today]);

  const providersInTab = useMemo(
    () =>
      FORECAST_PROVIDERS.filter(
        (provider) =>
          (tab === 'all' || tab === provider) && entries.some((entry) => entry.type === provider)
      ),
    [entries, tab]
  );
  const active = enabled && providersInTab.length > 0;
  const manualQuotaSnapshots = useQuotaStore((state) => state.manualQuotaSnapshots);
  const hasMissing = useCallback(
    (candidate: QuotaHistory) =>
      hasUnrecordedForecastAccount(
        candidate,
        entries.map((entry) => ({ provider: entry.type, file: entry.file }))
      ),
    [entries]
  );
  const backfill = useMemo(
    () => ({ fromMs: backfillFrom, hasMissing }),
    [backfillFrom, hasMissing]
  );
  const { history, loading, error, unsupported } = useQuotaHistory(
    fetchFrom,
    active,
    refreshKey,
    backfill
  );

  const effectiveHistory = useMemo(
    () => mergeQuotaHistoryWithSnapshots(history, manualQuotaSnapshots, now),
    [history, manualQuotaSnapshots, now]
  );
  useEffect(() => {
    onHistory?.(effectiveHistory);
  }, [effectiveHistory, onHistory]);

  const providerLabel = useCallback((provider: ForecastProvider) => getTypeLabel(t, provider), [t]);
  const planLabel = useCallback(
    (provider: string, plan: string) => {
      if (!plan) return t('quota_forecast.plan_unknown');
      const key = `${provider}_quota.plan_${plan}`;
      const translated = t(key);
      return translated !== key ? translated : plan.charAt(0).toUpperCase() + plan.slice(1);
    },
    [t]
  );

  const pools = useMemo(
    () =>
      buildForecastPools(effectiveHistory, entries, {
        planWeights: prefs.planWeights,
        showEmails: prefs.showEmails,
      }).filter((pool) => providersInTab.includes(pool.provider)),
    [effectiveHistory, entries, prefs.planWeights, prefs.showEmails, providersInTab]
  );

  const horizon = useMemo(() => addLocalDays(now, PROJECTION_HORIZON_DAYS), [now]);
  const forecasts = useMemo(
    () =>
      pools.map((pool) => ({
        pool,
        forecast: buildPoolForecast(pool.accounts, {
          now,
          from: range.from,
          to: range.to,
          burnWindowHours: prefs.burnWindowHours,
          futureUsage: prefs.futureUsage,
          horizon,
          weeklyResetRouting: priorityRouting,
        }),
      })),
    [
      horizon,
      now,
      pools,
      prefs.burnWindowHours,
      prefs.futureUsage,
      priorityRouting,
      range.from,
      range.to,
    ]
  );

  // Only what the cards below actually chart: nothing while history is off or failed.
  const charted = enabled && !unsupported && !error && history?.enabled !== false;
  const poolSummaries = useMemo(
    () => summarizePools(charted ? forecasts : []),
    [charted, forecasts]
  );
  useEffect(() => {
    onPools?.(poolSummaries);
  }, [onPools, poolSummaries]);

  const weightRows = useMemo<WeightRow[]>(
    () =>
      pools.flatMap((pool) =>
        pool.plans.map((plan) => ({
          key: plan.key,
          label: `${providerLabel(pool.provider)} · ${planLabel(pool.provider, plan.plan)}`,
          weight: plan.weight,
          defaultWeight: plan.defaultWeight,
          count: plan.count,
        }))
      ),
    [planLabel, pools, providerLabel]
  );

  if (!enabled || providersInTab.length === 0) return null;

  const rangeLabel = t('quota_forecast.range', {
    from: formatMonthDay(range.from, locale),
    to: formatMonthDay(addLocalDays(range.to, -1), locale),
  });

  let notice: string | null = null;
  if (unsupported) notice = t('quota_forecast.unsupported');
  else if (error) notice = t('quota_forecast.load_failed', { message: error });
  else if (history && !history.enabled) notice = t('quota_forecast.disabled');

  // Multi-account pools keep the full chart; single-account pools and pool notices
  // share a grid of shorter cards so one account does not take a full-size chart.
  const isCompact = (pool: ForecastPool) => pool.accounts.length <= 1;
  const fullPools = forecasts.filter(({ pool }) => !isCompact(pool));
  const compactPools = forecasts.filter(({ pool }) => isCompact(pool));
  const renderPool = ({ pool, forecast }: (typeof forecasts)[number]) =>
    pool.accounts.length > 0 ? (
      <PoolForecastCard
        key={pool.provider}
        pool={pool}
        forecast={forecast}
        view={prefs.view}
        burnWindowHours={prefs.burnWindowHours}
        showAccounts={prefs.showAccounts}
        from={range.from}
        to={range.to}
        now={now}
        horizon={horizon}
        resolvedTheme={resolvedTheme}
        planLabel={(plan) => planLabel(pool.provider, plan)}
        compact={isCompact(pool)}
      />
    ) : (
      <div key={pool.provider} className={styles.notice} role="status">
        {loading && !history
          ? t('quota_forecast.loading', { provider: providerLabel(pool.provider) })
          : t('quota_forecast.collecting', { provider: providerLabel(pool.provider) })}
      </div>
    );

  return (
    <section className={styles.section} aria-label={t('quota_forecast.section_label')}>
      <ForecastToolbar
        prefs={prefs}
        onPrefsChange={onPrefsChange}
        weightRows={weightRows}
        rangeLabel={rangeLabel}
        isCurrentRange={activeDay === today}
        onShiftRange={(direction) => setAnchorDay(addLocalDays(activeDay, direction * 7))}
        onToday={() => setAnchorDay(null)}
      />

      <div className={styles.cards}>
        {notice ? (
          <div className={styles.notice} role="status">
            {notice}
          </div>
        ) : (
          <>
            {fullPools.map(renderPool)}
            {compactPools.length > 0 && (
              <div className={styles.compactGrid}>{compactPools.map(renderPool)}</div>
            )}
          </>
        )}
      </div>
    </section>
  );
}
