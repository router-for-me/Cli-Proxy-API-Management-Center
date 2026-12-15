/**
 * 单卡额度操作：刷新 + Codex 重置积分。
 * 流程 1:1 移植旧 QuotaSection（confirm modal、resetting 再入守卫、
 * generation-guarded commit、成功/失败通知），仅把 config 换成 adapter。
 */

import { useCallback, useState } from 'react';
import { useTranslation } from 'react-i18next';
import {
  captureQuotaCacheGeneration,
  commitIfQuotaCacheCurrent,
  useAuthStore,
  useNotificationStore,
  useQuotaStore,
} from '@/stores';
import { extractManualQuotaSnapshot } from '../forecast/manualQuotaCache';
import { confirmResetCredit } from '../providers/codex/confirmResetCredit';
import type { AuthFileItem } from '@/types';
import { getStatusFromError } from '@/utils/quota';
import { getQuotaCacheKey } from '@/utils/quota/identity';
import { enrichQuotaInBackground } from '../quotaEnrichment';
import { getQuotaMap, getQuotaSetter, type QuotaAdapter, type QuotaCardState } from '../providers';

const getQuotaState = (adapter: QuotaAdapter, file: AuthFileItem): QuotaCardState | undefined =>
  getQuotaMap(adapter)[getQuotaCacheKey(file)];

export function useQuotaActions(disableControls: boolean) {
  const { t } = useTranslation();
  const showNotification = useNotificationStore((state) => state.showNotification);
  const [resettingQuotaName, setResettingQuotaName] = useState<string | null>(null);

  const refreshQuota = useCallback(
    async (file: AuthFileItem, adapter: QuotaAdapter) => {
      if (disableControls || file.disabled) return;
      const cacheKey = getQuotaCacheKey(file);
      if (resettingQuotaName === cacheKey) return;
      if (getQuotaState(adapter, file)?.status === 'loading') return;
      const cacheGeneration = captureQuotaCacheGeneration(file.name);
      const setQuota = getQuotaSetter(adapter);

      setQuota((prev) => ({
        ...prev,
        [cacheKey]: adapter.buildLoadingState(),
      }));

      try {
        const data = await adapter.fetchQuota(file, t);
        commitIfQuotaCacheCurrent(cacheGeneration, () => {
          const successState = adapter.buildSuccessState(data);
          setQuota((prev) => ({
            ...prev,
            [cacheKey]: successState,
          }));
          const snapshot = extractManualQuotaSnapshot(adapter.type, file, successState);
          if (snapshot) {
            useQuotaStore
              .getState()
              .recordManualQuotaSnapshot(useAuthStore.getState().apiBase, snapshot);
          }
          void enrichQuotaInBackground(adapter, file, data, successState, t);
          showNotification(t('auth_files.quota_refresh_success', { name: file.name }), 'success');
        });
      } catch (err: unknown) {
        const message = err instanceof Error ? err.message : t('common.unknown_error');
        const status = getStatusFromError(err);
        commitIfQuotaCacheCurrent(cacheGeneration, () => {
          setQuota((prev) => ({
            ...prev,
            [cacheKey]: adapter.buildErrorState(message, status, err),
          }));
          showNotification(
            t('auth_files.quota_refresh_failed', { name: file.name, message }),
            'error'
          );
        });
      }
    },
    [disableControls, resettingQuotaName, showNotification, t]
  );

  const resetQuota = useCallback(
    (file: AuthFileItem, adapter: QuotaAdapter) => {
      const resetQuotaFn = adapter.resetQuota;
      if (!resetQuotaFn) return;
      if (disableControls || file.disabled) return;
      const cacheKey = getQuotaCacheKey(file);
      const quota = getQuotaState(adapter, file);
      if (quota?.status === 'loading' || resettingQuotaName === cacheKey) return;

      confirmResetCredit(file, quota, t, async (creditId) => {
        // A refresh or credential invalidation can replace the list while the picker is open.
        if (getQuotaState(adapter, file) !== quota) {
          showNotification(t('codex_quota.reset_credit_unavailable'), 'warning');
          return;
        }
        const cacheGeneration = captureQuotaCacheGeneration(file.name);
        const setQuota = getQuotaSetter(adapter);
        setResettingQuotaName(cacheKey);
        try {
          const state = await resetQuotaFn(file, t, creditId);
          commitIfQuotaCacheCurrent(cacheGeneration, () => {
            setQuota((prev) => ({
              ...prev,
              [cacheKey]: state,
            }));
            if (state.status === 'success') {
              const snapshot = extractManualQuotaSnapshot(adapter.type, file, state);
              if (snapshot) {
                useQuotaStore
                  .getState()
                  .recordManualQuotaSnapshot(useAuthStore.getState().apiBase, snapshot);
              }
            }
            if (state.status === 'error') {
              showNotification(state.error ?? t('common.unknown_error'), 'warning');
            } else {
              showNotification(t('codex_quota.reset_success', { name: file.name }), 'success');
            }
          });
        } catch (err: unknown) {
          const message = err instanceof Error ? err.message : t('common.unknown_error');
          commitIfQuotaCacheCurrent(cacheGeneration, () => {
            showNotification(t('codex_quota.reset_failed', { name: file.name, message }), 'error');
          });
        } finally {
          setResettingQuotaName((current) => (current === cacheKey ? null : current));
        }
      });
    },
    [disableControls, resettingQuotaName, showNotification, t]
  );

  return { resettingQuotaName, refreshQuota, resetQuota };
}
