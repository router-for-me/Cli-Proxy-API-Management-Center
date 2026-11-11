/** Provider quota row: identity, retained observations, loading/error state and actions. */

import { useState, type CSSProperties } from 'react';
import { usePrivacyStore } from '@/stores/usePrivacyStore';
import { privacyText } from '@/utils/privacy';
import { useTranslation } from 'react-i18next';
import { Link } from 'react-router-dom';
import { IconAlertTriangle, IconKey, IconRefreshCw } from '@/components/ui/icons';
import type { ClaudeQuotaState, ResolvedTheme } from '@/types';
import { resolveQuotaErrorMessage } from '@/utils/quota';
import { getQuotaPrivacyDisplayName } from '@/utils/quota/identity';
import {
  getAuthFileIcon,
  getThemeSurfaceIconBackground,
  getTypeLabel,
  isThemeSurfaceIconProvider,
} from '@/features/authFiles/constants';
import { quotaAccountLabel } from '../accountLabel';
import { bindQuotaClasses } from '../types';
import { QUOTA_ADAPTERS, type QuotaCardState } from '../providers';
import { isQuotaRefreshDisabled, quotaRowDomId, type QuotaFileEntry } from '../logic';
import { useClaudeResetGrants } from '../providers/claude/ClaudeResetGrants';
import { ClaudeResetGrantDialog } from '../providers/claude/ClaudeResetGrantDialog';
import { ClaudeResetGrantDetails } from '../providers/claude/ClaudeResetGrantDetails';
import { hasClaudeUsageData } from '../providers/claude/data';
import bodyStyles from './QuotaBody.module.scss';
import styles from './QuotaCard.module.scss';

/** Bind the quota-page styles to the shared rendering contract. */
const quotaClasses = bindQuotaClasses(bodyStyles, 'QuotaBody.module.scss');

export type QuotaCardProps = {
  entry: QuotaFileEntry;
  quota?: QuotaCardState;
  resolvedTheme: ResolvedTheme;
  canRefresh: boolean;
  resetting: boolean;
  /** Initial cascade delay; null disables entrance motion for later mounts. */
  entranceDelayMs?: number | null;
  onRefresh: () => void;
  onReset: () => void;
};

export function QuotaCard(props: QuotaCardProps) {
  const {
    entry,
    quota,
    resolvedTheme,
    canRefresh,
    resetting,
    entranceDelayMs,
    onRefresh,
    onReset,
  } = props;
  const { t } = useTranslation();
  const adapter = QUOTA_ADAPTERS[entry.type];
  const file = entry.file;
  const retainedClaudeUsage =
    entry.type === 'claude' && hasClaudeUsageData(quota as ClaudeQuotaState | undefined);
  const privacyEnabled = usePrivacyStore((state) => state.enabled);
  const displayName = getQuotaPrivacyDisplayName(file, privacyEnabled);
  const account = quotaAccountLabel(file, privacyEnabled);

  // Capture the entrance delay only at mount, without a render-time ref read.
  const [mountEntranceDelayMs] = useState<number | null>(entranceDelayMs ?? null);
  const entranceStyle =
    mountEntranceDelayMs === null
      ? undefined
      : ({ '--card-delay': `${mountEntranceDelayMs}ms` } as CSSProperties);

  const status = quota?.status ?? 'idle';
  const loading = status === 'loading';

  // The identity column keeps the last known plan summary while a refresh is in
  // flight or failed, matching the loading/error rows in the Figma states frame.
  const [planQuota, setPlanQuota] = useState<QuotaCardState | undefined>(() =>
    status === 'success' ? quota : undefined
  );
  if (status === 'success' && quota !== planQuota) {
    setPlanQuota(quota);
  }
  const claudeReset = useClaudeResetGrants(
    file,
    entry.type === 'claude' && status !== 'idle',
    !canRefresh || loading || resetting,
    quota,
    onRefresh
  );
  const providerType =
    entry.type === 'plugin'
      ? String(
          file.quotaProvider ?? file['quota_provider'] ?? file.provider ?? file.type ?? 'plugin'
        )
      : entry.type;
  const iconSrc = getAuthFileIcon(providerType, resolvedTheme);
  const typeLabel = getTypeLabel(t, providerType);
  const errorMessage = privacyText(
    privacyEnabled,
    resolveQuotaErrorMessage(t, quota?.errorStatus, quota?.error || t('common.unknown_error')),
    [file.email, file.projectId]
  );
  // Claude banked resets join the plan chip row; their expiry list follows it. Reset
  // availability feedback comes after the quota itself: it is secondary to the reading.
  const showClaudeReset = entry.type === 'claude' && status === 'success';
  const claudePlanItems = showClaudeReset ? (
    <span className={quotaClasses.codexPlanItem}>
      <span className={quotaClasses.codexPlanLabel}>{t('claude_reset.remaining')}</span>
      <span className={quotaClasses.codexPlanValue}>{claudeReset.count ?? '--'}</span>
    </span>
  ) : undefined;
  const claudeAfterPlan = showClaudeReset ? (
    <ClaudeResetGrantDetails grants={claudeReset.grants} classes={quotaClasses} />
  ) : undefined;
  const claudeResetMessage =
    showClaudeReset && claudeReset.message ? (
      <div role="status" className={`${quotaClasses.codexResetCreditsError} ${styles.resetNote}`}>
        {t(`claude_reset.${claudeReset.message}`)}
      </div>
    ) : null;
  const showReset =
    status === 'success' &&
    Boolean(adapter.resetQuota) &&
    quota !== undefined &&
    Boolean(adapter.canResetQuota?.(quota));

  return (
    <article
      id={quotaRowDomId(entry)}
      tabIndex={-1}
      className={`${styles.card} ${mountEntranceDelayMs === null ? '' : styles.cardEnter}`}
      style={entranceStyle}
      data-provider={entry.type}
      data-status={status}
    >
      <header className={styles.head}>
        <span
          className={styles.iconWrap}
          title={typeLabel}
          style={
            isThemeSurfaceIconProvider(providerType)
              ? { background: getThemeSurfaceIconBackground(resolvedTheme) }
              : undefined
          }
        >
          {iconSrc ? (
            <img src={iconSrc} alt="" className={styles.icon} />
          ) : (
            <span className={styles.iconFallback}>{typeLabel.slice(0, 1).toUpperCase()}</span>
          )}
        </span>
        <div className={styles.identity}>
          <span className={styles.fileName} title={displayName}>
            {account.primary}
          </span>
          {account.secondary && <span className={styles.fileMeta}>{account.secondary}</span>}
          {planQuota && status !== 'idle' && (
            <div className={bodyStyles.planSlot}>
              <adapter.Body
                quota={planQuota}
                classes={quotaClasses}
                planItems={claudePlanItems}
                part="plan"
              />
            </div>
          )}
        </div>
      </header>

      {loading ? (
        <footer className={styles.actionRow}>
          <span role="status" className={styles.loadingLabel}>
            {t(`${adapter.i18nPrefix}.loading`)}
          </span>
        </footer>
      ) : (
        <footer className={styles.actionRow}>
          {entry.type === 'claude' && status !== 'idle' && (
            <button
              type="button"
              className={styles.actionPill}
              disabled={claudeReset.blocked}
              onClick={claudeReset.openDialog}
              aria-haspopup="dialog"
              title={t(`claude_reset.${claudeReset.buttonLabel}`)}
            >
              <IconRefreshCw size={13} className={claudeReset.busy ? styles.spinning : undefined} />
              {t(`claude_reset.${claudeReset.buttonLabel}`)}
            </button>
          )}
          {showReset && (
            <button
              type="button"
              className={styles.actionPill}
              onClick={onReset}
              disabled={!canRefresh || loading || resetting}
              title={t('codex_quota.reset_button')}
            >
              <IconRefreshCw size={13} className={resetting ? styles.spinning : undefined} />
              {t('codex_quota.reset_button')}
            </button>
          )}
          <button
            type="button"
            className={styles.actionPill}
            onClick={onRefresh}
            disabled={isQuotaRefreshDisabled(canRefresh, loading, resetting || claudeReset.busy)}
            title={t('auth_files.quota_refresh_hint')}
          >
            <IconRefreshCw size={13} className={loading ? styles.spinning : undefined} />
            {t('auth_files.quota_refresh_single')}
          </button>
        </footer>
      )}
      <div className={styles.body}>
        {status === 'idle' ? (
          <p className={styles.idleBody}>{t('quota_management.summary_idle')}</p>
        ) : loading && !retainedClaudeUsage ? (
          <div className={styles.skeleton} aria-busy="true">
            {[0, 1].map((row) => (
              <div key={row} className={styles.skeletonRow} aria-hidden="true">
                <span className={styles.skeletonLabel} />
                <span className={styles.skeletonTrack} />
                <span className={styles.skeletonReset} />
              </div>
            ))}
          </div>
        ) : status === 'error' ? (
          <div className={styles.errorBlock}>
            <div className={styles.errorStrip} role="alert">
              <IconAlertTriangle size={16} aria-hidden="true" />
              {t(`${adapter.i18nPrefix}.load_failed`, { message: errorMessage })}
            </div>
            {/* An expired/revoked token can't be fixed by refreshing: offer the OAuth flow. */}
            {quota?.errorStatus === 401 && (
              <Link to="/oauth" className={styles.signInLink}>
                <IconKey size={14} aria-hidden="true" />
                {t('quota_management.sign_in_again')}
              </Link>
            )}
          </div>
        ) : quota && !retainedClaudeUsage ? (
          <adapter.Body
            quota={quota}
            classes={quotaClasses}
            afterPlan={claudeAfterPlan}
            part="details"
          />
        ) : !retainedClaudeUsage ? (
          <div className={styles.idleHint}>{t('quota_management.summary_idle')}</div>
        ) : null}
        {retainedClaudeUsage && quota && (
          <adapter.Body
            quota={quota}
            classes={quotaClasses}
            afterPlan={claudeAfterPlan}
            part="details"
          />
        )}
        {claudeResetMessage}
      </div>
      {entry.type === 'claude' && (
        <ClaudeResetGrantDialog
          open={claudeReset.open}
          grants={claudeReset.grants}
          selected={claudeReset.selected}
          canRedeemGrant={claudeReset.canRedeemGrant}
          onSelect={claudeReset.selectGrant}
          busy={claudeReset.busy}
          loading={claudeReset.loading}
          pendingGrantId={claudeReset.pendingGrantId}
          message={claudeReset.message}
          name={displayName}
          onConfirm={() => void claudeReset.confirm()}
          onClose={claudeReset.closeDialog}
        />
      )}
    </article>
  );
}
