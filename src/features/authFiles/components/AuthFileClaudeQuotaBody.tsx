import { useTranslation } from 'react-i18next';
import type { AuthFileItem } from '@/types';
import type { QuotaClassMap } from '@/features/quota/types';
import { QUOTA_ADAPTERS, type QuotaCardState } from '@/features/quota/providers';
import { useClaudeResetGrants } from '@/features/quota/providers/claude/ClaudeResetGrants';
import { ClaudeResetGrantDetails } from '@/features/quota/providers/claude/ClaudeResetGrantDetails';

export type AuthFileClaudeQuotaBodyProps = {
  file: AuthFileItem;
  quota: QuotaCardState;
  classes: QuotaClassMap;
  disabled: boolean;
  onRefresh: () => void;
};

/**
 * Claude usage plus its banked resets, as on the quota page: the remaining count joins the
 * plan row and each reset's kind and expiry follow it. It only reads; it never spends.
 */
export function AuthFileClaudeQuotaBody(props: AuthFileClaudeQuotaBodyProps) {
  const { file, quota, classes, disabled, onRefresh } = props;
  const { t } = useTranslation();
  const Body = QUOTA_ADAPTERS.claude.Body;
  const claudeReset = useClaudeResetGrants(
    file,
    quota.status !== 'idle',
    disabled,
    quota,
    onRefresh
  );
  const showReset = quota.status === 'success';
  const planItems = showReset ? (
    <span className={classes.codexPlanItem}>
      <span className={classes.codexPlanLabel}>{t('claude_reset.remaining')}</span>
      <span className={classes.codexPlanValue}>{claudeReset.count ?? '--'}</span>
    </span>
  ) : undefined;
  const afterPlan = showReset ? (
    <>
      <ClaudeResetGrantDetails grants={claudeReset.grants} classes={classes} />
      {claudeReset.message && (
        <div role="status" className={classes.codexResetCreditsError}>
          {t(`claude_reset.${claudeReset.message}`)}
        </div>
      )}
    </>
  ) : undefined;
  return <Body quota={quota} classes={classes} planItems={planItems} afterPlan={afterPlan} />;
}
