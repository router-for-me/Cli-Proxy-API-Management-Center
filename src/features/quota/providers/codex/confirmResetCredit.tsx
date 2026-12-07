import type { TFunction } from 'i18next';
import type { QuotaCardState } from '@/features/quota/providers';
import { apiClient } from '@/services/api/client';
import { useNotificationStore } from '@/stores/useNotificationStore';
import type { AuthFileItem, CodexQuotaState } from '@/types';
import { selectableResetCredits } from '@/utils/quota/resetCredits';

/**
 * Fork: no credit picker. A reset always spends the manual reset that expires soonest,
 * chosen again when the user confirms, so one that lapsed in between is never sent.
 */
export function confirmResetCredit(
  file: AuthFileItem,
  quota: QuotaCardState | undefined,
  t: TFunction,
  onRedeem: (creditId: string) => Promise<void>
) {
  const credits = (quota as CodexQuotaState | undefined)?.rateLimitResetCredits ?? [];
  const { showConfirmation, showNotification } = useNotificationStore.getState();
  const warnRefresh = () => showNotification(t('codex_quota.reset_credit_unavailable'), 'warning');
  if (!selectableResetCredits(credits).length) {
    warnRefresh();
    return;
  }

  const revision = apiClient.getConnectionRevision();
  showConfirmation({
    title: t('codex_quota.reset_confirm_title'),
    message: t('codex_quota.reset_confirm_message', { name: file.name }),
    confirmText: t('codex_quota.reset_confirm_button'),
    variant: 'primary',
    onConfirm: async () => {
      if (revision !== apiClient.getConnectionRevision()) return;
      const [soonest] = selectableResetCredits(credits);
      if (!soonest) {
        warnRefresh();
        return;
      }
      await onRedeem(soonest.id);
    },
  });
}
