import type { TFunction } from 'i18next';
import type {
  AntigravityQuotaSubscription,
  AntigravityQuotaSummaryPayload,
  AuthFileItem,
  PluginListEntry,
  PluginQuotaMetric,
  PluginQuotaState,
} from '@/types';
import { apiClient } from '@/services/api/client';
import { authFilesApi } from '@/services/api/authFiles';
import { pluginsApi } from '@/services/api/plugins';
import { normalizeAuthIndex } from '@/utils/authIndex';
import {
  buildAntigravityQuotaGroups,
  isDisabledAuthFile,
  isPluginQuotaFile,
  selectedQuotaPluginId,
} from '@/utils/quota';
import type { QuotaProviderData } from '../types';

type PluginQuotaPayload = AntigravityQuotaSummaryPayload & {
  serverTimeOffsetMs?: number;
  server_time_offset_ms?: number;
  subscription?: Partial<AntigravityQuotaSubscription> | null;
  summary?: Array<Partial<PluginQuotaMetric>>;
};

type PluginQuotaData = {
  groups: PluginQuotaState['groups'];
  subscription: AntigravityQuotaSubscription | null;
  summary: PluginQuotaMetric[];
  supportsReset: boolean;
};

// Match routing's effective reset instants when the vendor clock differs from ours.
export const buildPluginQuotaGroups = (payload: PluginQuotaPayload): PluginQuotaState['groups'] => {
  const groups = buildAntigravityQuotaGroups(payload);
  const offset = payload.serverTimeOffsetMs ?? payload.server_time_offset_ms ?? 0;
  if (!Number.isSafeInteger(offset) || Math.abs(offset) > 7 * 24 * 3600 * 1000 || offset === 0)
    return groups;
  return groups.map((group) => ({
    ...group,
    buckets: group.buckets.map((bucket) => {
      if (bucket.resetAtMs == null) return bucket;
      const resetAtMs = bucket.resetAtMs - offset;
      if (!Number.isFinite(new Date(resetAtMs).getTime())) return bucket;
      return { ...bucket, resetAtMs, resetTime: new Date(resetAtMs).toISOString() };
    }),
  }));
};

export const normalizePluginQuotaSummary = (
  summary: PluginQuotaPayload['summary']
): PluginQuotaMetric[] => {
  if (!Array.isArray(summary)) return [];
  return summary.flatMap((metric) => {
    const key = typeof metric.key === 'string' ? metric.key.trim() : '';
    const label = typeof metric.label === 'string' ? metric.label.trim() : '';
    if (!key || !label || typeof metric.value !== 'number' || !Number.isFinite(metric.value))
      return [];
    const format =
      metric.format === 'currency' || metric.format === 'number' || metric.format === 'date'
        ? metric.format
        : undefined;
    if (
      format === 'date' &&
      (metric.value <= 0 || !Number.isFinite(new Date(metric.value * 1000).getTime()))
    )
      return [];
    const unit =
      typeof metric.unit === 'string' && metric.unit.trim() ? metric.unit.trim() : undefined;
    const currency =
      format === 'currency' &&
      typeof metric.currency === 'string' &&
      /^[A-Z]{3}$/.test(metric.currency)
        ? metric.currency
        : undefined;
    return [{ key, label, value: metric.value, unit, format, currency }];
  });
};

const normalizeSubscription = (
  subscription: PluginQuotaPayload['subscription']
): AntigravityQuotaSubscription | null => {
  if (!subscription) return null;
  const value = (field: unknown) =>
    typeof field === 'string' && field.trim() ? field.trim() : null;
  return {
    plan: value(subscription.plan),
    tierName: value(subscription.tierName),
    tierId: value(subscription.tierId),
  };
};

const normalizeProviderId = (value: unknown) =>
  typeof value === 'string' ? value.trim().toLowerCase() : '';

/**
 * Compatibility heuristic for older v8 credentials without quotaPluginId.
 * Prefer a quota identifier, plugin ID, then any declared OAuth identifier. A
 * plugin matched only through DescribeQuota's supported providers is not exposed by /plugins,
 * so fall back to the sole quota plugin when exactly one is registered.
 */
export const resolveQuotaPluginId = (
  plugins: readonly PluginListEntry[],
  provider: string
): string | null => {
  const target = normalizeProviderId(provider);
  if (!target) return null;
  const candidates = plugins.filter((plugin) => plugin.registered && plugin.supportsQuota);
  const match =
    candidates.find((plugin) => normalizeProviderId(plugin.quotaProvider) === target) ??
    candidates.find((plugin) => normalizeProviderId(plugin.id) === target) ??
    candidates.find((plugin) => normalizeProviderId(plugin.oauthProvider) === target) ??
    candidates.find((plugin) =>
      (plugin.oauthProviders ?? []).some((id) => normalizeProviderId(id) === target)
    ) ??
    (candidates.length === 1 ? candidates[0] : undefined);
  return match?.id ?? null;
};

const PLUGIN_LIST_TTL_MS = 30_000;
let pluginListCache: {
  revision: number;
  expiresAt: number;
  promise: Promise<PluginListEntry[]>;
} | null = null;

/** Refresh-all fans out per credential; share one plugin list per connection. */
const loadQuotaPlugins = (): Promise<PluginListEntry[]> => {
  const revision = apiClient.getConnectionRevision();
  const now = Date.now();
  if (pluginListCache && pluginListCache.revision === revision && pluginListCache.expiresAt > now) {
    return pluginListCache.promise;
  }
  const promise = pluginsApi.list().then((response) => response.plugins);
  const entry = { revision, expiresAt: now + PLUGIN_LIST_TTL_MS, promise };
  pluginListCache = entry;
  promise.catch(() => {
    if (pluginListCache === entry) pluginListCache = null;
  });
  return promise;
};

export const resetPluginQuotaRouteCache = () => {
  pluginListCache = null;
};

export const fetchPluginQuota = async (
  file: AuthFileItem,
  t: TFunction
): Promise<PluginQuotaData> => {
  const authIndex = normalizeAuthIndex(file.authIndex ?? file['auth_index']);
  if (!authIndex) throw new Error(t('plugin_quota.missing_auth_index'));

  const provider = String(file.quotaProvider ?? file['quota_provider'] ?? '').trim();
  // New v8 credentials carry the host's authoritative selection, including multi-provider
  // plugins and healthy alternatives. Do not re-resolve it against a stale plugin list.
  let pluginId = selectedQuotaPluginId(file);
  if (!pluginId) {
    // Older v8 servers may advertise declarative probes, which have no v8 quota route.
    if (!provider) throw new Error(t('plugin_quota.probe_unsupported'));
    pluginId = resolveQuotaPluginId(await loadQuotaPlugins(), provider) ?? undefined;
  }
  if (!pluginId) throw new Error(t('plugin_quota.plugin_not_found', { provider }));

  const payload = await apiClient.post<PluginQuotaPayload>(
    `/plugins/${encodeURIComponent(pluginId)}/quota`,
    { auth_index: authIndex }
  );
  // The v8 plugin list exposes version and quota support, without reset
  // capabilities. ZCode's manual reset contract starts with version 0.2.6.
  const plugin =
    pluginId === 'omc-zcode-oauth'
      ? (await loadQuotaPlugins().catch(() => [])).find((entry) => entry.id === pluginId)
      : undefined;
  const version = plugin?.metadata?.version?.match(/^(\d+)\.(\d+)\.(\d+)(?:$|-)/);
  const supportsReset =
    pluginId === 'omc-zcode-oauth' &&
    Boolean(
      version &&
      (Number(version[1]) > 0 ||
        Number(version[2]) > 2 ||
        (Number(version[2]) === 2 && Number(version[3]) >= 6))
    );
  return {
    supportsReset,
    groups: buildPluginQuotaGroups(payload),
    subscription: normalizeSubscription(payload.subscription),
    summary: normalizePluginQuotaSummary(payload.summary),
  };
};

export const resetPluginQuota = async (
  file: AuthFileItem,
  t: TFunction,
  resetType: string
): Promise<PluginQuotaState> => {
  const authIndex = normalizeAuthIndex(file.authIndex ?? file['auth_index']);
  if (!authIndex) throw new Error(t('plugin_quota.missing_auth_index'));
  const provider = String(file.quotaProvider ?? file['quota_provider'] ?? '').trim();
  const pluginId =
    selectedQuotaPluginId(file) ?? resolveQuotaPluginId(await loadQuotaPlugins(), provider);
  if (!pluginId) throw new Error(t('plugin_quota.plugin_not_found', { provider }));
  if (pluginId !== 'omc-zcode-oauth' || !['FIVE_HOUR', 'WEEK'].includes(resetType)) {
    throw new Error(t('plugin_quota.reset_credit_unavailable'));
  }
  // Authenticated extension declared by the ZCode plugin. The generic quota
  // DELETE endpoint carries no reset-window selection.
  await apiClient.postPluginManagement('/v0/management/zcode/reset', {
    auth_index: authIndex,
    reset_type: resetType,
  });
  try {
    await authFilesApi.resetCooldown(authIndex);
    return { status: 'success', ...(await fetchPluginQuota(file, t)) };
  } catch {
    // Redemption succeeded. Preserve that result and let the user refresh again.
    return {
      status: 'error',
      groups: [],
      subscription: null,
      summary: [],
      error: t('plugin_quota.reset_refresh_failed'),
    };
  }
};

export const resetWindowOptions = (quota: PluginQuotaState) => [
  {
    id: 'FIVE_HOUR',
    labelKey: 'plugin_quota.reset_five_hour',
    count: quota.summary.find((metric) => metric.key === 'five_hour_resets')?.value ?? 0,
  },
  {
    id: 'WEEK',
    labelKey: 'plugin_quota.reset_weekly',
    count: quota.summary.find((metric) => metric.key === 'weekly_resets')?.value ?? 0,
  },
];

export const PLUGIN_CONFIG: QuotaProviderData<PluginQuotaState, PluginQuotaData> = {
  type: 'plugin',
  i18nPrefix: 'plugin_quota',
  filterFn: (file) => isPluginQuotaFile(file) && !isDisabledAuthFile(file),
  fetchQuota: fetchPluginQuota,
  resetQuota: resetPluginQuota,
  canResetQuota: (quota) => quota.supportsReset === true,
  storeSelector: (state) => state.pluginQuota,
  storeSetter: 'setPluginQuota',
  buildLoadingState: () => ({ status: 'loading', groups: [], subscription: null, summary: [] }),
  buildSuccessState: (data) => ({ status: 'success', ...data }),
  buildErrorState: (error, errorStatus) => ({
    status: 'error',
    groups: [],
    subscription: null,
    summary: [],
    error,
    errorStatus,
  }),
};
