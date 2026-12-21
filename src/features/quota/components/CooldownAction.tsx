import { InfoTip } from '@/components/ui/Tooltip';
import { useEffect, useRef } from 'react';
import { useTranslation } from 'react-i18next';
import { apiClient } from '@/services/api/client';
import { useNotificationStore, useQuotaStore } from '@/stores';
import { recheckCooldowns } from '../providers/codex/recheckCooldowns';
import styles from './QuotaHeader.module.scss';

type Props = {
  disabled: boolean;
  busy: boolean;
  setBusy: (value: boolean) => void;
  reload: () => Promise<void>;
};

export function CooldownAction({ disabled, busy, setBusy, reload }: Props) {
  const { t } = useTranslation();
  const running = useRef(false);
  const mounted = useRef(false);
  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
    };
  }, []);
  const start = () => {
    if (disabled || running.current) return;
    const revision = apiClient.getConnectionRevision();
    const generation = useQuotaStore.getState().cacheGeneration;
    const current = () =>
      mounted.current &&
      revision === apiClient.getConnectionRevision() &&
      generation === useQuotaStore.getState().cacheGeneration;
    const { showConfirmation, showNotification } = useNotificationStore.getState();
    showConfirmation({
      title: t('quota_management.cooldown_update'),
      message: t('quota_management.cooldown_confirm'),
      confirmText: t('quota_management.cooldown_start'),
      variant: 'primary',
      onConfirm: async () => {
        if (!current() || running.current) return;
        running.current = true;
        setBusy(true);
        try {
          const counts = await recheckCooldowns(current);
          if (!current()) return;
          const empty = counts.updated + counts.kept + counts.failed === 0;
          showNotification(
            empty
              ? t('quota_management.cooldown_empty')
              : t('quota_management.cooldown_result', counts),
            counts.failed ? 'warning' : empty ? 'info' : 'success'
          );
          await reload();
        } catch {
          if (current()) showNotification(t('notification.refresh_failed'), 'error');
        } finally {
          running.current = false;
          if (mounted.current) setBusy(false);
        }
      },
    });
  };
  return (
    <div className={styles.cooldownGroup}>
      <button
        type="button"
        className={styles.cooldownAction}
        onClick={start}
        disabled={disabled || busy}
        aria-busy={busy}
      >
        <svg
          className={busy ? styles.spinning : undefined}
          width="15"
          height="15"
          viewBox="0 0 24 24"
          fill="none"
          stroke="currentColor"
          strokeWidth="1.9"
          strokeLinecap="round"
          strokeLinejoin="round"
          aria-hidden="true"
        >
          <path d="M3 11a9 9 0 1 1 2.3 7M3 5v6h6M12 7v5l3 2" />
        </svg>
        {t(busy ? 'quota_management.cooldown_busy' : 'quota_management.cooldown_update')}
      </button>
      <InfoTip
        icon="?"
        label={t('quota_management.cooldown_help')}
        content={t('quota_management.cooldown_hint')}
      />
    </div>
  );
}
