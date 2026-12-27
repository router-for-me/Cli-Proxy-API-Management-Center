import { useMemo } from 'react';
import { useTranslation } from 'react-i18next';
import type { GoogleUltraQuotaState } from '@/types';
import { buildResetDisplay, parseIsoToMs } from '@/utils/quota';
import { useNow } from '@/hooks/useNow';
import { QuotaMeter } from '../../components/QuotaMeter';
import { QuotaResetLabel } from '../../components/QuotaResetLabel';
import { collectQuotaRowInstants, pickUrgentRowId } from '../../resetSchedule';
import type { QuotaBodyProps } from '../../types';

export function GoogleUltraQuotaBody({ quota, classes }: QuotaBodyProps<GoogleUltraQuotaState>) {
  const { t, i18n } = useTranslation();
  const now = useNow();
  const soonestRowId = useMemo(
    () => pickUrgentRowId(collectQuotaRowInstants('google-ultra', quota), now),
    [quota, now]
  );
  return (
    <>
      {quota.groups.map((group) => (
        <div key={group.id} className={classes.antigravityQuotaGroup}>
          <div className={classes.antigravityQuotaGroupTitle}>{group.label}</div>
          {group.buckets.map((bucket, index) => {
            const percent = Number((bucket.remainingFraction * 100).toFixed(2));
            const resetAtMs = bucket.resetAtMs ?? parseIsoToMs(bucket.resetTime);
            const resetDisplay = buildResetDisplay(null, resetAtMs, now, i18n.resolvedLanguage);
            const soon = bucket.id === soonestRowId;
            return (
              <div
                key={bucket.id}
                className={classes.quotaRow}
                title={soon ? t('quota_management.soonest_row_hint') : undefined}
              >
                <div className={classes.quotaRowHeader}>
                  <span className={classes.quotaModel}>{t(bucket.label)}</span>
                  <div className={classes.quotaMeta}>
                    <span className={classes.quotaPercent}>
                      {t('plugin_quota.remaining_percent', { percent })}
                    </span>
                    {resetDisplay && (
                      <QuotaResetLabel display={resetDisplay} classes={classes} soon={soon} />
                    )}
                  </div>
                </div>
                <QuotaMeter percent={percent} classes={classes} index={index} />
              </div>
            );
          })}
        </div>
      ))}
    </>
  );
}
