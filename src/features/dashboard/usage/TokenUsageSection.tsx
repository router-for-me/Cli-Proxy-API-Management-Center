import { useCallback, useMemo, useState } from 'react';
import { useTranslation } from 'react-i18next';
import type { UsageGroupBy, UsageSummary } from '@/services/api';
import { UsageChart, type ChartSeries, type TooltipRow } from './UsageChart';
import { UsageSpark } from './UsageSpark';
import {
  OTHER_GROUP_KEY,
  buildDisplayGroups,
  bucketTotals,
  cacheHitRates,
  formatMoney,
  formatMoneyShort,
  formatShare,
  formatTokens,
  mergeModels,
} from './usageModel';
import type { UsageHistoryState } from './useUsageHistory';
import type { UsagePrefs } from './usagePrefs';
import styles from './TokenUsage.module.scss';

const RANGES = [1, 7, 30, 90] as const;
const GROUPS: UsageGroupBy[] = ['client', 'provider', 'model', 'account'];

interface TokenUsageSectionProps {
  prefs: UsagePrefs;
  onPrefsChange: (patch: Partial<UsagePrefs>) => void;
  history: UsageHistoryState;
}

export function TokenUsageSection({ prefs, onPrefsChange, history }: TokenUsageSectionProps) {
  const { t, i18n } = useTranslation();
  const { summary, status, revision } = history;
  const locale = i18n.language;

  const formatBucket = useCallback(
    (ms: number, long: boolean) => {
      const date = new Date(ms);
      if (summary?.bucket === 'hour') {
        return date.toLocaleString(
          locale,
          long
            ? { weekday: 'short', month: 'short', day: 'numeric', hour: 'numeric' }
            : { hour: 'numeric' }
        );
      }
      return date.toLocaleDateString(
        locale,
        long
          ? { weekday: 'short', month: 'short', day: 'numeric' }
          : { month: 'short', day: 'numeric' }
      );
    },
    [locale, summary?.bucket]
  );

  const controls = (
    <div className={styles.controls}>
      <div className={styles.seg} role="group" aria-label={t('dashboard.usage.range_aria')}>
        {RANGES.map((days) => (
          <button
            key={days}
            type="button"
            className={prefs.days === days ? styles.segOn : undefined}
            aria-pressed={prefs.days === days}
            onClick={() => onPrefsChange({ days })}
          >
            {t(`dashboard.usage.range_${days === 1 ? '24h' : `${days}d`}`)}
          </button>
        ))}
      </div>
      <select
        className={styles.select}
        aria-label={t('dashboard.usage.group_aria')}
        value={prefs.groupBy}
        onChange={(event) => onPrefsChange({ groupBy: event.target.value as UsageGroupBy })}
      >
        {GROUPS.map((group) => (
          <option key={group} value={group}>
            {t(`dashboard.usage.group_${group}`)}
          </option>
        ))}
      </select>
    </div>
  );

  return (
    <section className={styles.usage} aria-label={t('dashboard.usage.eyebrow')}>
      <header className={styles.usageHead}>
        <span className={styles.eyebrow}>{t('dashboard.usage.eyebrow')}</span>
        {controls}
      </header>

      {!summary ? (
        <div className={styles.card}>
          <p className={styles.placeholder}>
            {status === 'error' ? t('dashboard.usage.error') : t('dashboard.usage.loading')}
          </p>
        </div>
      ) : (
        <UsageBody
          summary={summary}
          prefs={prefs}
          onPrefsChange={onPrefsChange}
          revision={revision}
          formatBucket={formatBucket}
        />
      )}
    </section>
  );
}

interface UsageBodyProps {
  summary: UsageSummary;
  prefs: UsagePrefs;
  onPrefsChange: (patch: Partial<UsagePrefs>) => void;
  revision: number;
  formatBucket: (ms: number, long: boolean) => string;
}

function UsageBody({ summary, prefs, onPrefsChange, revision, formatBucket }: UsageBodyProps) {
  const { t } = useTranslation();
  const [hidden, setHidden] = useState<Record<string, boolean>>({});
  const [chartRevision, setChartRevision] = useState(0);
  const totals = summary.totals;
  const hourly = summary.bucket === 'hour';
  const buckets = summary.series.buckets;

  const groups = useMemo(() => buildDisplayGroups(summary), [summary]);
  const colorOf = useMemo(() => {
    const map = new Map<string, string>();
    for (const group of groups) for (const member of group.members) map.set(member, group.color);
    return map;
  }, [groups]);
  const perBucket = useMemo(() => bucketTotals(summary), [summary]);
  const hitRates = useMemo(() => cacheHitRates(summary), [summary]);

  const groupLabel = (key: string, foldedCount: number) =>
    key === OTHER_GROUP_KEY ? t('dashboard.usage.other', { value: foldedCount }) : key;
  const sessionsLabel = (count: number) =>
    count === 1
      ? t('dashboard.usage.session_single')
      : t('dashboard.usage.sessions', { value: count.toLocaleString() });

  const isCost = prefs.metric === 'cost';
  const mainSeries: ChartSeries[] = groups
    .filter((group) => !hidden[group.key])
    .map((group) => ({
      key: group.key,
      label: groupLabel(group.key, group.foldedCount),
      color: group.color,
      values: isCost ? group.costSeries : group.tokenSeries,
    }));
  const mainTitle = t(
    `dashboard.usage.chart_${hourly ? 'hourly' : 'daily'}_${isCost ? 'cost' : 'tokens'}`
  );
  const fmtTip = isCost ? formatMoney : formatTokens;

  const mainTooltip = (i: number): TooltipRow[] => {
    const rows: TooltipRow[] = [...mainSeries]
      .sort((a, b) => (b.values[i] ?? 0) - (a.values[i] ?? 0))
      .map((s) => ({ label: s.label, value: fmtTip(s.values[i] ?? 0), color: s.color }));
    if (mainSeries.length > 1) {
      const total = mainSeries.reduce((sum, s) => sum + (s.values[i] ?? 0), 0);
      rows.push({ label: t('dashboard.usage.total'), value: fmtTip(total), total: true });
    }
    return rows;
  };

  const metaParts = [
    sessionsLabel(totals.sessions),
    t('dashboard.usage.requests', { value: totals.requests.toLocaleString() }),
  ];
  if (totals.failed)
    metaParts.push(t('dashboard.usage.failed', { value: totals.failed.toLocaleString() }));

  const output = summary.series.types.output;
  const peakOutput = Math.max(0, ...output);
  const allInput = totals.cacheRead + totals.uncachedInput + totals.cacheWrite;

  const kpis = [
    {
      key: 'processed',
      value: formatTokens(totals.tokens),
      series: perBucket.tokens,
      fmt: formatTokens,
      caption: '',
    },
    {
      key: 'cached',
      value: formatTokens(totals.cacheRead),
      series: summary.series.types.cacheRead,
      fmt: formatTokens,
      caption: '',
    },
    {
      key: 'uncached',
      value: formatTokens(totals.uncachedInput),
      series: summary.series.types.input,
      fmt: formatTokens,
      caption: '',
    },
    {
      key: 'output',
      value: formatTokens(totals.output),
      series: output,
      fmt: formatTokens,
      caption: totals.reasoning
        ? t('dashboard.usage.kpi_reasoning', { value: formatTokens(totals.reasoning) })
        : '',
    },
    {
      key: 'requests',
      value: totals.requests.toLocaleString(),
      series: summary.series.requests,
      fmt: (v: number) => Math.round(v).toLocaleString(),
      caption: totals.failed
        ? t('dashboard.usage.failed', { value: totals.failed.toLocaleString() })
        : '',
    },
    {
      key: 'cost',
      value: formatMoney(totals.cost),
      series: perBucket.cost,
      fmt: formatMoney,
      caption: totals.cacheSavings
        ? t('dashboard.usage.kpi_saved', { value: formatMoney(totals.cacheSavings) })
        : '',
    },
  ];

  const typeParts = [
    { key: 'input', value: totals.uncachedInput, color: 'var(--usage-type-input)' },
    { key: 'cache_read', value: totals.cacheRead, color: 'var(--usage-type-cache-read)' },
    { key: 'cache_write', value: totals.cacheWrite, color: 'var(--usage-type-cache-write)' },
    { key: 'output', value: totals.output, color: 'var(--usage-type-output)' },
  ];
  const typeTotal = typeParts.reduce((sum, part) => sum + part.value, 0);

  return (
    <>
      {/* ---------- Hero: total + per-group legend + main chart ---------- */}
      <div className={`${styles.card} ${styles.heroCard}`}>
        <div className={styles.heroSide}>
          <div className={styles.big}>{formatTokens(totals.tokens)}</div>
          <div className={styles.sub}>{metaParts.join(' · ')}</div>
          <ul className={styles.groups}>
            {groups.length === 0 && (
              <li className={styles.sub}>{t('dashboard.usage.no_traffic')}</li>
            )}
            {groups.map((group) => (
              <li key={group.key}>
                <button
                  type="button"
                  className={`${styles.groupRow} ${hidden[group.key] ? styles.groupHidden : ''}`}
                  aria-pressed={!hidden[group.key]}
                  title={t('dashboard.usage.toggle_series')}
                  onClick={() =>
                    setHidden((current) => ({ ...current, [group.key]: !current[group.key] }))
                  }
                >
                  <i
                    className={styles.dot}
                    style={{ background: group.color }}
                    aria-hidden="true"
                  />
                  <span className={styles.groupName}>
                    {groupLabel(group.key, group.foldedCount)}
                    <small>{sessionsLabel(group.sessions)}</small>
                  </span>
                  <span className={styles.groupValue}>{formatTokens(group.tokens)}</span>
                  <span className={styles.groupMeta}>
                    {t('dashboard.usage.share_meta', {
                      share: formatShare(group.share),
                      cost: formatMoney(group.cost),
                    })}
                  </span>
                </button>
              </li>
            ))}
          </ul>
        </div>
        <div className={styles.heroChart}>
          <div className={styles.cardHead}>
            <h2 className={styles.cardTitle}>{mainTitle}</h2>
            <div className={styles.seg} role="group" aria-label={t('dashboard.usage.metric_aria')}>
              {(['tokens', 'cost'] as const).map((metric) => (
                <button
                  key={metric}
                  type="button"
                  className={prefs.metric === metric ? styles.segOn : undefined}
                  aria-pressed={prefs.metric === metric}
                  onClick={() => {
                    onPrefsChange({ metric });
                    setChartRevision((value) => value + 1);
                  }}
                >
                  {t(`dashboard.usage.metric_${metric}`)}
                </button>
              ))}
            </div>
          </div>
          <UsageChart
            kind="area"
            buckets={buckets}
            series={mainSeries}
            height={340}
            formatAxis={isCost ? formatMoneyShort : formatTokens}
            formatBucket={formatBucket}
            tooltipRows={mainTooltip}
            ariaLabel={mainTitle}
            revision={revision * 1000 + chartRevision}
          />
        </div>
      </div>

      {/* ---------- KPI tiles ---------- */}
      <div className={styles.kpis}>
        {kpis.map((kpi) => (
          <UsageSpark
            key={kpi.key}
            label={t(`dashboard.usage.kpi_${kpi.key}`)}
            value={kpi.value}
            caption={kpi.caption}
            values={kpi.series}
            format={kpi.fmt}
            formatBucket={formatBucket}
            buckets={buckets}
            revision={revision}
          />
        ))}
      </div>

      {/* ---------- Output + cache hit rate ---------- */}
      <div className={styles.grid2}>
        <div className={styles.card}>
          <div className={styles.cardHead}>
            <h2 className={styles.cardTitle}>
              {t(`dashboard.usage.output_${hourly ? 'hourly' : 'daily'}`)}
            </h2>
            <span className={styles.hint}>
              {t('dashboard.usage.peak', { value: formatTokens(peakOutput) })}
            </span>
          </div>
          <UsageChart
            kind="bars"
            buckets={buckets}
            series={[
              {
                key: 'output',
                label: t('dashboard.usage.tip_output'),
                color: 'var(--usage-accent)',
                values: output,
              },
            ]}
            height={210}
            formatAxis={formatTokens}
            formatBucket={formatBucket}
            ariaLabel={t(`dashboard.usage.output_${hourly ? 'hourly' : 'daily'}`)}
            revision={revision}
            tooltipRows={(i) => {
              const rows: TooltipRow[] = [
                {
                  label: t('dashboard.usage.tip_output'),
                  value: formatTokens(output[i] ?? 0),
                  color: 'var(--usage-accent)',
                },
                {
                  label: t('dashboard.usage.tip_uncached'),
                  value: formatTokens(summary.series.types.input[i] ?? 0),
                },
              ];
              const requests = summary.series.requests[i] ?? 0;
              if (requests) {
                rows.push({
                  label: t('dashboard.usage.tip_avg_output'),
                  value: formatTokens((output[i] ?? 0) / requests),
                });
              }
              return rows;
            }}
          />
        </div>
        <div className={styles.card}>
          <div className={styles.cardHead}>
            <h2 className={styles.cardTitle}>{t('dashboard.usage.hit_title')}</h2>
            {allInput > 0 && (
              <span className={styles.hint}>
                {t('dashboard.usage.hit_overall', {
                  value: formatShare(totals.cacheRead / allInput),
                })}
              </span>
            )}
          </div>
          <UsageChart
            kind="area"
            buckets={buckets}
            series={[
              {
                key: 'hit',
                label: t('dashboard.usage.tip_hit'),
                color: 'var(--usage-series-6)',
                values: hitRates,
              },
            ]}
            height={210}
            yMax={1}
            formatAxis={(v) => `${Math.round(v * 100)}%`}
            formatBucket={formatBucket}
            ariaLabel={t('dashboard.usage.hit_title')}
            revision={revision}
            tooltipRows={(i) => {
              const rate = hitRates[i];
              if (rate === null || rate === undefined) {
                return [{ label: t('dashboard.usage.tip_no_input'), value: '—' }];
              }
              const types = summary.series.types;
              return [
                {
                  label: t('dashboard.usage.tip_hit'),
                  value: formatShare(rate),
                  color: 'var(--usage-series-6)',
                },
                {
                  label: t('dashboard.usage.tip_cache_read'),
                  value: formatTokens(types.cacheRead[i] ?? 0),
                },
                {
                  label: t('dashboard.usage.tip_uncached_write'),
                  value: formatTokens((types.input[i] ?? 0) + (types.cacheWrite[i] ?? 0)),
                },
              ];
            }}
          />
        </div>
      </div>

      {/* ---------- Token types ---------- */}
      <div className={styles.card}>
        <div className={styles.cardHead}>
          <h2 className={styles.cardTitle}>{t('dashboard.usage.types_title')}</h2>
          {typeTotal > 0 && (
            <span className={styles.hint}>
              {t('dashboard.usage.types_total', { value: formatTokens(typeTotal) })}
            </span>
          )}
        </div>
        <div className={styles.typeBar}>
          {typeParts
            .filter((part) => part.value > 0)
            .map((part) => (
              <span
                key={part.key}
                style={{
                  flex: Math.max(part.value / (typeTotal || 1), 0.006),
                  background: part.color,
                }}
                title={`${t(`dashboard.usage.type_${part.key}`)} ${formatTokens(part.value)}`}
              />
            ))}
        </div>
        <div className={styles.legend}>
          {typeParts.map((part) => (
            <span key={part.key}>
              <i className={styles.swatch} style={{ background: part.color }} aria-hidden="true" />
              {t(`dashboard.usage.type_${part.key}`)}
              <b>{formatTokens(part.value)}</b>
              <em>{formatShare(typeTotal ? part.value / typeTotal : 0)}</em>
            </span>
          ))}
          {totals.reasoning > 0 && (
            <span>
              {t('dashboard.usage.type_reasoning')}
              <b>{formatTokens(totals.reasoning)}</b>
            </span>
          )}
        </div>
      </div>

      {/* ---------- Breakdown ---------- */}
      <UsageBreakdown
        summary={summary}
        view={prefs.view}
        onViewChange={(view) => onPrefsChange({ view })}
        colorOf={colorOf}
        perBucket={perBucket}
        formatBucket={formatBucket}
      />
    </>
  );
}

interface UsageBreakdownProps {
  summary: UsageSummary;
  view: UsagePrefs['view'];
  onViewChange: (view: UsagePrefs['view']) => void;
  colorOf: Map<string, string>;
  perBucket: { tokens: number[]; cost: number[] };
  formatBucket: (ms: number, long: boolean) => string;
}

function UsageBreakdown({
  summary,
  view,
  onViewChange,
  colorOf,
  perBucket,
  formatBucket,
}: UsageBreakdownProps) {
  const { t } = useTranslation();
  const total = summary.totals.tokens;
  const models = useMemo(() => mergeModels(summary), [summary]);
  const requests = summary.series.requests;
  const dayRows = useMemo(
    () =>
      summary.series.buckets
        .map((_, i) => i)
        .filter((i) => perBucket.tokens[i] > 0 || (requests[i] ?? 0) > 0)
        .reverse(),
    [summary.series.buckets, perBucket.tokens, requests]
  );

  const shareBar = (fraction: number, color: string) => (
    <span
      className={styles.shareBar}
      style={{ width: `${Math.max(fraction * 100, 1.5)}%`, background: color }}
      aria-hidden="true"
    />
  );

  return (
    <div className={styles.card}>
      <div className={styles.cardHead}>
        <h2 className={styles.cardTitle}>{t('dashboard.usage.breakdown_title')}</h2>
        <div className={styles.seg} role="group" aria-label={t('dashboard.usage.view_aria')}>
          {(['model', 'day'] as const).map((option) => (
            <button
              key={option}
              type="button"
              className={view === option ? styles.segOn : undefined}
              aria-pressed={view === option}
              onClick={() => onViewChange(option)}
            >
              {t(`dashboard.usage.view_${option}`)}
            </button>
          ))}
        </div>
      </div>
      <div className={styles.tableWrap}>
        <table className={styles.table}>
          <thead>
            {view === 'model' ? (
              <tr>
                <th className={styles.left}>{t('dashboard.usage.col_rank')}</th>
                <th className={styles.left}>{t('dashboard.usage.col_model')}</th>
                <th className={styles.optional}>{t('dashboard.usage.col_requests')}</th>
                <th>{t('dashboard.usage.col_cost')}</th>
                <th>{t('dashboard.usage.col_share')}</th>
                <th>{t('dashboard.usage.col_tokens')}</th>
              </tr>
            ) : (
              <tr>
                <th className={styles.left}>{t('dashboard.usage.col_date')}</th>
                <th className={styles.left} aria-hidden="true" />
                <th className={styles.optional}>{t('dashboard.usage.col_requests')}</th>
                <th>{t('dashboard.usage.col_cost')}</th>
                <th>{t('dashboard.usage.col_share')}</th>
                <th>{t('dashboard.usage.col_tokens')}</th>
              </tr>
            )}
          </thead>
          <tbody>
            {view === 'model' &&
              models.map((model, index) => {
                const color = colorOf.get(model.leadGroup) ?? 'var(--usage-series-other)';
                return (
                  <tr key={model.model || index}>
                    <td className={`${styles.left} ${styles.rank}`}>{index + 1}</td>
                    <td className={`${styles.left} ${styles.nameCell}`}>
                      <span className={styles.modelName}>
                        <i
                          className={styles.dot}
                          style={{ background: color }}
                          aria-hidden="true"
                        />
                        {model.model || t('dashboard.usage.unknown_model')}
                      </span>
                      {shareBar(models[0]?.tokens ? model.tokens / models[0].tokens : 0, color)}
                    </td>
                    <td className={`${styles.muted} ${styles.optional}`}>
                      {model.requests.toLocaleString()}
                    </td>
                    <td className={model.unpriced ? styles.muted : undefined}>
                      {model.unpriced ? t('dashboard.usage.unpriced') : formatMoney(model.cost)}
                    </td>
                    <td className={styles.muted}>
                      {formatShare(total ? model.tokens / total : 0)}
                    </td>
                    <td>{formatTokens(model.tokens)}</td>
                  </tr>
                );
              })}
            {view === 'day' &&
              dayRows.map((i) => {
                const max = Math.max(1, ...dayRows.map((row) => perBucket.tokens[row]));
                return (
                  <tr key={summary.series.buckets[i]}>
                    <td className={styles.left}>{formatBucket(summary.series.buckets[i], true)}</td>
                    <td className={`${styles.left} ${styles.nameCell}`}>
                      {shareBar(perBucket.tokens[i] / max, 'var(--usage-accent)')}
                    </td>
                    <td className={`${styles.muted} ${styles.optional}`}>
                      {(requests[i] ?? 0).toLocaleString()}
                    </td>
                    <td>{formatMoney(perBucket.cost[i])}</td>
                    <td className={styles.muted}>
                      {formatShare(total ? perBucket.tokens[i] / total : 0)}
                    </td>
                    <td>{formatTokens(perBucket.tokens[i])}</td>
                  </tr>
                );
              })}
            {((view === 'model' && models.length === 0) ||
              (view === 'day' && dayRows.length === 0)) && (
              <tr>
                <td className={`${styles.left} ${styles.muted}`} colSpan={6}>
                  {t('dashboard.usage.no_traffic')}
                </td>
              </tr>
            )}
          </tbody>
        </table>
      </div>
      <p className={styles.note}>
        {t('dashboard.usage.price_note')}
        {summary.totals.unpricedTokens > 0 &&
          ` ${t('dashboard.usage.unpriced_note', { value: formatTokens(summary.totals.unpricedTokens) })}`}
      </p>
    </div>
  );
}

const HISTORY_CONFIG_SNIPPET = `observability:
  usage:
    history:
      enabled: true
      retention-days: 90`;

/** UsageDisabledNote explains how to turn on token usage history when the backend has it off. */
export function UsageDisabledNote() {
  const { t } = useTranslation();
  return (
    <section className={styles.card} aria-label={t('dashboard.usage.disabled_title')}>
      <h2 className={styles.cardTitle}>{t('dashboard.usage.disabled_title')}</h2>
      <p className={styles.note}>{t('dashboard.usage.disabled_hint')}</p>
      <pre className={styles.snippet}>{HISTORY_CONFIG_SNIPPET}</pre>
    </section>
  );
}
