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
  useNotificationStore,
} from '@/stores';
import { apiClient } from '@/services/api/client';
import { confirmResetCredit } from '../providers/codex/confirmResetCredit';
import { ResetWindowPicker } from '../providers/plugin/ResetWindowPicker';
import { resetWindowOptions } from '../providers/plugin/data';
import { createElement } from 'react';
import type { PluginQuotaState } from '@/types';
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

      const prefix = adapter.type === 'plugin' ? 'plugin_quota' : 'codex_quota';
      const redeem = async (creditId: string) => {
        // A refresh or credential invalidation can replace the list while the picker is open.
        if (getQuotaState(adapter, file) !== quota) {
          showNotification(t(`${prefix}.reset_credit_unavailable`), 'warning');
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
            if (state.status === 'error') {
              showNotification(state.error ?? t('common.unknown_error'), 'warning');
            } else {
              showNotification(t(`${prefix}.reset_success`, { name: file.name }), 'success');
            }
          });
        } catch (err: unknown) {
          const message = err instanceof Error ? err.message : t('common.unknown_error');
          commitIfQuotaCacheCurrent(cacheGeneration, () => {
            showNotification(t(`${prefix}.reset_failed`, { name: file.name, message }), 'error');
          });
        } finally {
          setResettingQuotaName((current) => (current === cacheKey ? null : current));
        }
      };
      if (adapter.type === 'plugin') {
        const options = resetWindowOptions(quota as PluginQuotaState);
        let selected = options.find((option) => option.count > 0)?.id;
        if (!selected) {
          showNotification(t('plugin_quota.reset_credit_unavailable'), 'warning');
          return;
        }
        const revision = apiClient.getConnectionRevision();
        useNotificationStore.getState().showConfirmation({
          title: t('plugin_quota.reset_confirm_title'),
          message: createElement(ResetWindowPicker, {
            fileName: file.name,
            options,
            defaultId: selected,
            onSelect: (id: string) => {
              selected = id;
            },
            t,
          }),
          confirmText: t('plugin_quota.reset_button'),
          variant: 'primary',
          onConfirm: async () => {
            if (revision === apiClient.getConnectionRevision() && selected) await redeem(selected);
          },
        });
      } else {
        confirmResetCredit(file, quota, t, redeem);
      }
    },
    [disableControls, resettingQuotaName, showNotification, t]
  );

  return { resettingQuotaName, refreshQuota, resetQuota };
}
