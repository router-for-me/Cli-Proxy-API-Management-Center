import { useSyncExternalStore } from 'react';
import { useTranslation } from 'react-i18next';
import { Button } from '@/components/ui/Button';
import { IconChevronDown, IconRefreshCw } from '@/components/ui/icons';
import { InfoTip } from '@/components/ui/Tooltip';
import type { AuthFileCooldownSnapshot } from '@/types/authFile';
import { cooldownClock } from '@/features/cooldowns/logic';
import { formatDateTimeValue } from '@/utils/format';
import { cooldownReasonKey, summarizeCooldowns } from '@/features/authFiles/cooldowns';
import styles from './AuthFileCooldownSection.module.scss';

export type AuthFileCooldownSectionProps = {
  snapshot?: AuthFileCooldownSnapshot;
  defaultOpen?: boolean;
  /** Inside a card that supplies its own edge: no closing rule, compact pill action. */
  embedded?: boolean;
  resetting?: boolean;
  resetDisabled?: boolean;
  onReset?: () => void;
};

export function AuthFileCooldownSection({
  snapshot,
  defaultOpen = false,
  embedded = false,
  resetting = false,
  resetDisabled = false,
  onReset,
}: AuthFileCooldownSectionProps) {
  const { t } = useTranslation();
  if (!snapshot) return null; // Old backend: no claim about cooldown support or health.
  if (snapshot.records === null) {
    return <p className={styles.unknown}>{t('auth_files.cooldown_unknown')}</p>;
  }
  if (snapshot.records.length === 0) return null;
  return (
    <CooldownDetails
      snapshot={snapshot}
      defaultOpen={defaultOpen}
      embedded={embedded}
      resetting={resetting}
      resetDisabled={resetDisabled}
      onReset={onReset}
    />
  );
}

function CooldownDetails({
  snapshot,
  defaultOpen,
  embedded,
  resetting,
  resetDisabled,
  onReset,
}: {
  snapshot: AuthFileCooldownSnapshot;
  defaultOpen: boolean;
  embedded: boolean;
  resetting: boolean;
  resetDisabled: boolean;
  onReset?: () => void;
}) {
  const { t, i18n } = useTranslation();
  const now = useSyncExternalStore(
    cooldownClock.subscribe,
    cooldownClock.getSnapshot,
    cooldownClock.getSnapshot
  );
  const { rows, modelCount, credentialWide, earliestSeconds } = summarizeCooldowns(snapshot, now);
  const elapsed = earliestSeconds === 0;
  const duration = (seconds: number) => {
    if (seconds < 60) return t('auth_files.cooldown_seconds', { count: seconds });
    if (seconds < 3600) return t('auth_files.cooldown_minutes', { count: Math.ceil(seconds / 60) });
    return t('auth_files.cooldown_hours', { count: Math.ceil(seconds / 3600) });
  };
  const scopeLabel = credentialWide
    ? modelCount > 0
      ? t('auth_files.cooldown_credential_and_models', { count: modelCount })
      : t('auth_files.cooldown_credential')
    : t('auth_files.cooldown_models', { count: modelCount });

  return (
    <details
      open={defaultOpen || undefined}
      className={`${styles.section} ${embedded ? styles.embedded : ''} ${
        elapsed ? styles.elapsed : ''
      }`}
    >
      <summary className={styles.summary}>
        <span className={styles.summaryContent}>
          <span className={styles.scope}>
            {elapsed ? t('auth_files.cooldown_elapsed') : scopeLabel}
          </span>
          <span className={styles.next}>
            {elapsed
              ? t('auth_files.cooldown_refresh_hint')
              : t('auth_files.cooldown_earliest', { time: duration(earliestSeconds) })}
          </span>
        </span>
        <IconChevronDown size={14} className={styles.chevron} aria-hidden="true" />
      </summary>
      <div className={styles.body}>
        <ul className={styles.list}>
          {rows.map(({ record, remainingSeconds }, index) => (
            <li className={styles.row} key={`${record.scope}:${record.modelKey ?? ''}:${index}`}>
              <div className={styles.rowHead}>
                <span className={styles.model}>
                  {record.scope === 'credential'
                    ? t('auth_files.cooldown_scope_credential')
                    : record.modelKey}
                </span>
                <span className={styles.remaining}>
                  {remainingSeconds > 0
                    ? duration(remainingSeconds)
                    : t('auth_files.cooldown_timer_elapsed')}
                </span>
              </div>
              <div className={styles.reason}>
                <span>{t(cooldownReasonKey(record.reason))}</span>
                {record.httpStatus !== undefined && (
                  <span>{t('auth_files.cooldown_http_status', { status: record.httpStatus })}</span>
                )}
                {record.backoffLevel !== undefined && (
                  <span>{t('auth_files.cooldown_backoff', { level: record.backoffLevel })}</span>
                )}
              </div>
              <div className={styles.deadline}>
                {t('auth_files.cooldown_deadline')}{' '}
                <time dateTime={record.retryAt}>
                  {formatDateTimeValue(record.retryAt, i18n.language)}
                </time>
              </div>
            </li>
          ))}
        </ul>
        {/* 快照时间 + 解读说明（估算、到期不等于可用）收进提示；右侧是清除动作。 */}
        <div className={styles.foot}>
          <p className={styles.observed}>
            {snapshot.observedAt && (
              <>
                {t('auth_files.cooldown_observed')}{' '}
                <time dateTime={snapshot.observedAt}>
                  {formatDateTimeValue(snapshot.observedAt, i18n.language)}
                </time>
              </>
            )}
            <InfoTip
              content={t('auth_files.cooldown_note')}
              label={snapshot.observedAt ? t('auth_files.cooldown_observed') : undefined}
            />
          </p>
          {onReset && (
            <Button
              variant="secondary"
              size="sm"
              className={styles.resetButton}
              onClick={onReset}
              loading={resetting}
              disabled={resetDisabled}
              title={t('auth_files.cooldown_reset_hint')}
            >
              <span className={styles.resetButtonContent}>
                {!resetting && <IconRefreshCw size={embedded ? 13 : 14} aria-hidden="true" />}
                {t('auth_files.cooldown_reset_button')}
              </span>
            </Button>
          )}
        </div>
      </div>
    </details>
  );
}
