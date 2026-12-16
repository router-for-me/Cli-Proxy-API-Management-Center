import { captureApiCallApi, getApiCallErrorMessage } from '@/services/api/apiCall';
import { useConfigStore } from '@/stores/useConfigStore';
import { captureQuotaCacheGeneration, commitIfQuotaCacheCurrent } from '@/stores/useQuotaStore';
import type { AntigravityQuotaGroup, GoogleUltraQuotaState } from '@/types';
import { normalizeAuthIndex } from '@/utils/authIndex';
import { isRecord } from '@/utils/helpers';
import { createStatusError, isDisabledAuthFile, resolveAuthProvider } from '@/utils/quota';
import { normalizeTimestampForDateParse } from '@/utils/timestamp';
import type { QuotaProviderData } from '../types';

export function parseGoogleUltraGroup(body: unknown): AntigravityQuotaGroup | null {
  if (!isRecord(body)) return null;
  const percent =
    'remainingPercentage' in body ? body.remainingPercentage : body.remaining_percentage;
  if (
    percent != null &&
    (typeof percent !== 'number' || !Number.isFinite(percent) || percent < 0 || percent > 100)
  ) {
    return null;
  }

  const reset = 'resetTime' in body ? body.resetTime : body.reset_time;
  if (reset != null && typeof reset !== 'string') return null;
  const resetTime = reset ? normalizeTimestampForDateParse(reset) || undefined : undefined;
  const resetAtMs = resetTime ? Date.parse(resetTime) : null;
  if (
    resetTime &&
    (!/^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(?:\.\d+)?(?:Z|[+-]\d{2}:\d{2})$/.test(resetTime) ||
      !Number.isFinite(resetAtMs))
  ) {
    return null;
  }
  // Proto3 can omit zero remaining quota, but only a valid reset confirms exhaustion.
  if (percent == null && !resetTime) return null;

  return {
    id: 'google-ultra',
    label: 'Google AI Ultra',
    buckets: [
      {
        id: 'monthly',
        label: 'google_ultra_quota.monthly',
        remainingFraction: (percent ?? 0) / 100,
        resetTime,
        resetAtMs,
      },
    ],
  };
}

type Data = Pick<GoogleUltraQuotaState, 'groups'>;
export const GOOGLE_ULTRA_CONFIG: QuotaProviderData<GoogleUltraQuotaState, Data> = {
  type: 'google-ultra',
  i18nPrefix: 'google_ultra_quota',
  filterFn: (file) => resolveAuthProvider(file) === 'google-ultra' && !isDisabledAuthFile(file),
  fetchQuota: async (file, t) => {
    const authIndex = normalizeAuthIndex(file.authIndex ?? file.auth_index);
    if (!authIndex) throw new Error(t('plugin_quota.missing_auth_index'));
    const generation = captureQuotaCacheGeneration(file.name);
    const current = () => commitIfQuotaCacheCurrent(generation, () => {});
    const api = captureApiCallApi(current);
    const config = await useConfigStore.getState().fetchConfig();
    const version = config.googleUltraClientVersion;
    if (!version) throw new Error(t('auth_login.google_ultra_config_required'));
    if (!current()) throw new Error(t('common.unknown_error'));
    const result = await api.request({
      method: 'GET',
      authIndex,
      url: 'https://generativelanguage.googleapis.com/v1alpha:getUsagePerUserQuota',
      header: {
        Authorization: 'Bearer $TOKEN$',
        Accept: 'application/json',
        'User-Agent': version,
        'x-goog-api-client': version,
      },
    });
    if (result.statusCode < 200 || result.statusCode >= 300) {
      throw createStatusError(getApiCallErrorMessage(result), result.statusCode);
    }
    const group = parseGoogleUltraGroup(result.body);
    if (!group) throw new Error(t('plugin_quota.empty_data'));
    return { groups: [group] };
  },
  storeSelector: (state) => state.googleUltraQuota,
  storeSetter: 'setGoogleUltraQuota',
  buildLoadingState: () => ({ status: 'loading', groups: [] }),
  buildSuccessState: (data) => ({ status: 'success', ...data }),
  buildErrorState: (error, errorStatus) => ({ status: 'error', groups: [], error, errorStatus }),
};
