import type { TFunction } from 'i18next';
import type { QuotaCardState } from '@/features/quota/providers';
import { apiClient } from '@/services/api/client';
import { useNotificationStore } from '@/stores/useNotificationStore';
import type { AuthFileItem, CodexQuotaState } from '@/types';
import { selectableResetCredits } from '@/utils/quota/resetCredits';
import { ResetCreditPicker } from './ResetCreditPicker';

export function confirmResetCredit(
  file: AuthFileItem,
  quota: QuotaCardState | undefined,
  t: TFunction,
  onRedeem: (creditId: string) => Promise<void>
) {
  const credits = (quota as CodexQuotaState | undefined)?.rateLimitResetCredits ?? [];
  const options = selectableResetCredits(credits);
  const { showConfirmation, showNotification } = useNotificationStore.getState();
  const warnRefresh = () => showNotification(t('codex_quota.reset_credit_unavailable'), 'warning');
  if (!options.length) {
    warnRefresh();
    return;
  }

  const revision = apiClient.getConnectionRevision();
  let selectedId = options[0].id;
  showConfirmation({
    title: t('codex_quota.reset_confirm_title'),
    message: (
      <ResetCreditPicker
        fileName={file.name}
        options={options}
        defaultId={selectedId}
        onSelect={(creditId) => {
          selectedId = creditId;
        }}
        t={t}
      />
    ),
    confirmText: t('codex_quota.reset_confirm_button'),
    variant: 'primary',
    onConfirm: async () => {
      if (revision !== apiClient.getConnectionRevision()) return;
      if (!selectableResetCredits(credits).some(({ id }) => id === selectedId)) {
        warnRefresh();
        return;
      }
      await onRedeem(selectedId);
    },
  });
}
