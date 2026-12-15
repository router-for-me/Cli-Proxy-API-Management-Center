/**
 * Accounts grid: provider sections, one line per credential under a shared
 * column header. Window columns are shared within a section so meters line up
 * down the page.
 */

import { useMemo } from 'react';
import { useTranslation } from 'react-i18next';
import {
  getAuthFileIcon,
  getThemeSurfaceIconBackground,
  getTypeLabel,
  isThemeSurfaceIconProvider,
  type ResolvedTheme,
} from '@/features/authFiles/constants';
import { useNow } from '@/hooks/useNow';
import type { QuotaHistory, QuotaHistoryAccount } from '@/services/api/quotaHistory';
import { normalizeAuthIndex } from '@/utils/authIndex';
import { getQuotaCacheKey } from '@/utils/quota/identity';
import type { QuotaFileEntry } from '../logic';
import { formatJump, formatPoolPercent, formatUpcoming } from '../forecast/format';
import type { PoolSummary } from '../forecast/pools';
import type { QuotaCardState } from '../providers';
import { AccountRow } from './AccountRow';
import {
  effectiveCredentialStatus,
  historyWindowCells,
  liveWindowCells,
  priorityKeys,
  routingPlacement,
  sectionColumns,
  SESSION_WINDOW_ID,
  settleLiveCells,
  weeklyResetMs,
  type AccountWindowCell,
} from './rowModel';
import styles from './AccountsTable.module.scss';

/** Provider identity colors, matching the pool charts. */
const PROVIDER_COLORS: Record<string, { dark: string; light: string }> = {
  claude: { dark: '#e2987f', light: '#c2603d' },
  codex: { dark: '#90aadb', light: '#3f68b5' },
};
const NEUTRAL_COLOR = { dark: '#c4c4c4', light: '#5c5c5c' };

export type AccountsTableProps = {
  entries: QuotaFileEntry[];
  quotaFor: (entry: QuotaFileEntry) => QuotaCardState | undefined;
  nameFor: (entry: QuotaFileEntry) => string;
  history: QuotaHistory | null;
  /** Pool figures by provider, shown beside the provider name. */
  pools?: Record<string, PoolSummary>;
  priorityRouting: boolean;
  resolvedTheme: ResolvedTheme;
  canUseActions: boolean;
  resettingName: string | null;
  /** Codex only: how many credentials share an entry's account-level credit setting. */
  creditOverageCountFor?: (entry: QuotaFileEntry) => number | undefined;
  onRefresh: (entry: QuotaFileEntry) => void;
  onReset: (entry: QuotaFileEntry) => void;
};

const historyFor = (
  history: QuotaHistory | null,
  entry: QuotaFileEntry
): QuotaHistoryAccount | undefined => {
  const name = String(entry.file.name ?? '');
  const authIndex = normalizeAuthIndex(entry.file['auth_index'] ?? entry.file.authIndex);
  return history?.accounts.find(
    (account) =>
      account.provider === entry.type &&
      (account.fileName === name ||
        account.authId === name ||
        (authIndex !== null && account.authIndex === authIndex))
  );
};

/** Plan label from the live state, else from the recorded history. */
const planOf = (
  entry: QuotaFileEntry,
  quota: QuotaCardState | undefined,
  recordedPlan: string | undefined,
  t: (key: string) => string
): string | null => {
  const translate = (key: string) => {
    const value = t(key);
    return value === key ? null : value;
  };
  const live = quota?.status === 'success' ? (quota as unknown as Record<string, unknown>) : null;
  if (entry.type === 'claude') {
    const planType = typeof live?.planType === 'string' ? live.planType : null;
    if (planType) return translate(`claude_quota.${planType}`);
    return recordedPlan ? translate(`claude_quota.plan_${recordedPlan}`) : null;
  }
  if (entry.type === 'codex') {
    const planType = typeof live?.planType === 'string' ? live.planType : recordedPlan;
    return planType ? (translate(`codex_quota.plan_${planType}`) ?? planType) : null;
  }
  if (entry.type === 'devin' && typeof live?.plan === 'string') return live.plan;
  if (entry.type === 'meta') {
    const data = live?.data as { planName?: string } | undefined;
    return data?.planName ?? null;
  }
  if (entry.type === 'antigravity') {
    const subscription = live?.subscription as { tierName?: string | null; plan?: string | null };
    return subscription?.tierName ?? subscription?.plan ?? null;
  }
  return null;
};

export function AccountsTable(props: AccountsTableProps) {
  const { entries, quotaFor, nameFor, history, pools, priorityRouting, resolvedTheme } = props;
  const { canUseActions, resettingName, creditOverageCountFor, onRefresh, onReset } = props;
  const { t, i18n } = useTranslation();
  const locale = i18n.language || 'en';
  const now = useNow();

  const sections = useMemo(() => {
    const groups = new Map<string, QuotaFileEntry[]>();
    entries.forEach((entry) => {
      const group = groups.get(entry.type) ?? [];
      group.push(entry);
      groups.set(entry.type, group);
    });
    return Array.from(groups.entries()).map(([type, group]) => {
      const liveByEntry = group.map((entry) =>
        settleLiveCells(liveWindowCells(entry.type, quotaFor(entry), t), now)
      );
      const sectionLive = liveByEntry.flat();
      const rows = group.map((entry, index) => {
        const quota = quotaFor(entry);
        const recorded = historyFor(history, entry);
        const live = liveByEntry[index];
        let cells: AccountWindowCell[] = live;
        let recordedAtMs: number | null = null;
        if (live.length === 0 && quota?.status !== 'success') {
          const fromHistory = historyWindowCells(recorded, now, t, sectionLive);
          cells = fromHistory.cells;
          recordedAtMs = fromHistory.cells.length > 0 ? fromHistory.observedAtMs : null;
        }
        const placement = routingPlacement(
          recorded?.routing,
          weeklyResetMs(entry.type, cells),
          cells.some((cell) => cell.id === SESSION_WINDOW_ID),
          now
        );
        return {
          entry,
          quota,
          cells,
          recordedAtMs,
          savedResetGrants: recorded?.resetGrants ?? null,
          placement,
          plan: planOf(entry, quota, recorded?.plan, t),
        };
      });
      const columns = sectionColumns(rows.map((row) => row.cells));
      // Rows of one provider compete for the same requests, so they are ranked together.
      const boosted = priorityRouting
        ? priorityKeys(
            rows.map((row) => ({
              key: getQuotaCacheKey(row.entry.file),
              deadlineMs: row.placement.deadlineMs,
              status: effectiveCredentialStatus(row.entry.file, row.entry.type, row.cells, now)
                .status,
              sessionLimited: row.placement.sessionLimited,
            }))
          )
        : new Set<string>();
      const showBank = type === 'claude' || type === 'codex';
      // Fixed tracks only: the header and every row must resolve to the same columns.
      const gridTemplate = [
        'minmax(200px, 1.3fr)',
        `repeat(${Math.max(1, columns.length)}, minmax(128px, 1fr))`,
        // Capped, so the "use a reset" button stays beside its line on wide screens.
        showBank ? 'minmax(176px, 184px)' : '',
        '30px',
      ]
        .filter(Boolean)
        .join(' ');
      return { type, rows, columns, showBank, gridTemplate, boosted };
    });
  }, [entries, history, now, priorityRouting, quotaFor, t]);

  return (
    <div className={styles.table}>
      {sections.map((section) => {
        const label = getTypeLabel(t, section.type);
        const icon = getAuthFileIcon(section.type, resolvedTheme);
        const palette = PROVIDER_COLORS[section.type] ?? NEUTRAL_COLOR;
        const color = resolvedTheme === 'dark' ? palette.dark : palette.light;
        const pool = pools?.[section.type];
        return (
          <section key={section.type} className={styles.section} aria-label={label}>
            <header className={styles.sectionHeader}>
              {icon && (
                <span
                  className={styles.sectionIcon}
                  style={
                    isThemeSurfaceIconProvider(section.type)
                      ? { background: getThemeSurfaceIconBackground(resolvedTheme) }
                      : undefined
                  }
                >
                  <img src={icon} alt="" />
                </span>
              )}
              <h3 className={styles.sectionTitle}>{label}</h3>
              <span className={styles.sectionCount}>{section.rows.length}</span>
              {pool && (
                <span className={styles.sectionStats}>
                  <span className={styles.sectionStat}>
                    <strong>{formatPoolPercent(pool.remaining)}</strong>{' '}
                    {t('quota_accounts.pool_capacity', {
                      capacity: formatPoolPercent(pool.capacity),
                    })}
                  </span>
                  {pool.nextReset && (
                    <span className={styles.sectionStat}>
                      {t('quota_forecast.next_reset')} {formatJump(pool.nextReset.amount)}
                      {' · '}
                      {formatUpcoming(pool.nextReset.t, now, locale)}
                    </span>
                  )}
                </span>
              )}
            </header>
            {/* Visual only: each cell names its own column for assistive tech. */}
            <div
              className={styles.columns}
              style={{ gridTemplateColumns: section.gridTemplate }}
              aria-hidden="true"
            >
              <span>{t('quota_accounts.col_account')}</span>
              {section.columns.length === 0 && <span />}
              {section.columns.map((column) => (
                <span key={column.id} title={column.label}>
                  {column.label}
                </span>
              ))}
              {section.showBank && <span>{t('quota_accounts.col_resets')}</span>}
              <span />
            </div>
            <div role="list">
              {section.rows.map((row) => (
                <AccountRow
                  key={getQuotaCacheKey(row.entry.file)}
                  entry={row.entry}
                  quota={row.quota}
                  name={nameFor(row.entry)}
                  plan={row.plan}
                  columns={section.columns}
                  cells={row.cells}
                  recordedAtMs={row.recordedAtMs}
                  savedResetGrants={row.savedResetGrants}
                  showBank={section.showBank}
                  boosted={section.boosted.has(getQuotaCacheKey(row.entry.file))}
                  color={color}
                  gridTemplate={section.gridTemplate}
                  now={now}
                  locale={locale}
                  canRefresh={canUseActions && !row.entry.file.disabled}
                  resetting={resettingName === getQuotaCacheKey(row.entry.file)}
                  creditOverageSharedCount={creditOverageCountFor?.(row.entry)}
                  onRefresh={() => onRefresh(row.entry)}
                  onReset={() => onReset(row.entry)}
                />
              ))}
            </div>
          </section>
        );
      })}
    </div>
  );
}
