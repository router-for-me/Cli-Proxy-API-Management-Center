/**
 * Claude Mythos weekly window.
 *
 * Anthropic's /api/oauth/usage payload has no Mythos entry, so the plan rows
 * cannot show it. The server, however, keeps the unified rate-limit headers of
 * each model's latest reply per credential (`model_quotas`), and a Mythos reply
 * names the scoped window it counts against (for example `7d_oi`). This module
 * turns that passive observation into a plan row. It never sends a Mythos
 * request: availability comes from the credential's model list (cached), and
 * usage from replies the server has already seen.
 *
 * React-free so fixture tests can consume it directly.
 */

import type { TFunction } from 'i18next';
import type { AuthFileItem, AuthFileModelQuotaObservation, ClaudeQuotaWindow } from '@/types';
import { apiClient, authFilesApi } from '@/services/api';
import { formatQuotaResetTime } from '@/utils/quota';

export const CLAUDE_MYTHOS_WINDOW_ID = 'seven-day-mythos';
export const CLAUDE_MYTHOS_LABEL_KEY = 'claude_quota.seven_day_mythos';
/** How long a credential's model list answers "does it list Mythos?" before it is read again. */
export const CLAUDE_MYTHOS_MODEL_LIST_TTL_MS = 60 * 60 * 1000;

const MYTHOS_MODEL_PATTERN = /^claude-mythos(?:-|$)/i;
const UNIFIED_UTILIZATION_PATTERN = /^anthropic-ratelimit-unified-([a-z0-9_]+)-utilization$/;
/** Account-wide claims; the usage endpoint already shows them as the 5-hour and weekly rows. */
const ACCOUNT_CLAIMS = new Set(['5h', '7d']);
const DEFAULT_PERIOD_HOURS = 24 * 7;

export const isClaudeMythosModel = (modelId: string): boolean =>
  MYTHOS_MODEL_PATTERN.test(modelId.trim());

type ModelListCacheEntry = { expiresAtMs: number; listsMythos: boolean };
const modelListCache = new Map<string, ModelListCacheEntry>();

/** Seam for tests; production reads the server's own model list for the credential. */
export const claudeMythosModelSource = {
  listModelIds: async (credentialName: string): Promise<string[]> =>
    (await authFilesApi.getModelsForAuthFile(credentialName)).map((model) =>
      String(model?.id ?? '')
    ),
};

export const clearClaudeMythosModelCache = () => modelListCache.clear();

/**
 * Whether the server lists a Mythos model for this credential: true or false
 * from a cached model list, null when the list could not be read (not cached,
 * so the next refresh asks again). Keyed by connection, so another server's
 * answer is never reused.
 */
export async function credentialListsMythos(
  credentialName: string,
  nowMs: number = Date.now()
): Promise<boolean | null> {
  const name = credentialName.trim();
  if (!name) return null;
  const key = `${apiClient.getConnectionRevision()}:${name}`;
  const cached = modelListCache.get(key);
  if (cached && cached.expiresAtMs > nowMs) return cached.listsMythos;
  try {
    const ids = await claudeMythosModelSource.listModelIds(name);
    const listsMythos = ids.some(isClaudeMythosModel);
    modelListCache.set(key, { expiresAtMs: nowMs + CLAUDE_MYTHOS_MODEL_LIST_TTL_MS, listsMythos });
    return listsMythos;
  } catch {
    modelListCache.delete(key);
    return null;
  }
}

type ClaimReading = {
  claim: string;
  utilization: number;
  resetAtMs: number | null;
  rejected: boolean;
  observedAtMs: number | null;
};

const claimsIn = (observation: AuthFileModelQuotaObservation): string[] =>
  Object.keys(observation.signals)
    .map((name) => UNIFIED_UTILIZATION_PATTERN.exec(name)?.[1] ?? '')
    .filter(Boolean);

const readClaim = (
  observation: AuthFileModelQuotaObservation,
  claim: string
): ClaimReading | null => {
  const prefix = `anthropic-ratelimit-unified-${claim}-`;
  const rawUtilization = observation.signals[`${prefix}utilization`];
  const utilization = rawUtilization === undefined ? Number.NaN : Number(rawUtilization);
  if (!Number.isFinite(utilization) || utilization < 0) return null;
  const resetSeconds = Number(observation.signals[`${prefix}reset`]);
  return {
    claim,
    utilization,
    resetAtMs: Number.isFinite(resetSeconds) && resetSeconds > 0 ? resetSeconds * 1000 : null,
    rejected: (observation.signals[`${prefix}status`] ?? '').trim().toLowerCase() === 'rejected',
    observedAtMs: observation.observedAtMs,
  };
};

const periodHoursForClaim = (claim: string): number => {
  const match = /^(\d+)([hd])/.exec(claim);
  if (!match) return DEFAULT_PERIOD_HOURS;
  const count = Number(match[1]);
  return match[2] === 'd' ? count * 24 : count;
};

/**
 * The Mythos row for one credential, or null when it has no Mythos. The model
 * list decides that; when the list could not be read (`listsMythos` null), a
 * Mythos reply on record counts as having it.
 *
 * The window is the one Mythos replies name: their scoped claims, or the
 * account's weekly claim when they carry none. Its reading is the newest one
 * any model's latest reply carries for that claim (a later Fable reply on a
 * shared window is fresher than the last Mythos reply), and the most-used claim
 * wins when there are several.
 */
export function resolveClaudeMythosWindow(
  file: Pick<AuthFileItem, 'modelQuotas'>,
  listsMythos: boolean | null,
  nowMs: number,
  t: TFunction
): ClaudeQuotaWindow | null {
  const observations = Object.entries(file.modelQuotas ?? {});
  const mythosObservations = observations
    .filter(([model]) => isClaudeMythosModel(model))
    .map(([, observation]) => observation);
  if (listsMythos === false) return null;
  if (listsMythos === null && mythosObservations.length === 0) return null;

  const claimsOnMythos = new Set(mythosObservations.flatMap(claimsIn));
  const scoped = [...claimsOnMythos].filter((claim) => !ACCOUNT_CLAIMS.has(claim));
  const claims = scoped.length > 0 ? scoped : [...claimsOnMythos].filter((c) => c !== '5h');

  const readings = claims
    .map(
      (claim) =>
        observations
          .map(([, observation]) => readClaim(observation, claim))
          .filter((reading): reading is ClaimReading => reading !== null)
          .sort((left, right) => (right.observedAtMs ?? 0) - (left.observedAtMs ?? 0))[0]
    )
    .filter((reading): reading is ClaimReading => reading !== undefined)
    .sort((left, right) => right.utilization - left.utilization);
  const reading = readings[0];

  const base = {
    id: CLAUDE_MYTHOS_WINDOW_ID,
    label: t(CLAUDE_MYTHOS_LABEL_KEY),
    labelKey: CLAUDE_MYTHOS_LABEL_KEY,
  };

  if (!reading) {
    return {
      ...base,
      usedPercent: null,
      resetLabel: '-',
      resetAtMs: null,
      periodHours: DEFAULT_PERIOD_HOURS,
      noteKey: 'claude_quota.mythos_not_observed',
      noteAtMs: null,
    };
  }

  const periodHours = periodHoursForClaim(reading.claim);
  if (reading.resetAtMs !== null && reading.resetAtMs <= nowMs) {
    // The window rolled over after the last reply that reported it; nothing has
    // been observed in the new window yet.
    return {
      ...base,
      usedPercent: 0,
      resetLabel: '-',
      resetAtMs: null,
      periodHours,
      noteKey: 'claude_quota.mythos_reset_since',
      noteAtMs: reading.resetAtMs,
    };
  }

  const usedPercent = reading.rejected ? 100 : Math.min(100, reading.utilization * 100);
  return {
    ...base,
    usedPercent: Math.round(usedPercent * 10) / 10,
    resetLabel:
      reading.resetAtMs === null
        ? '-'
        : formatQuotaResetTime(new Date(reading.resetAtMs).toISOString()),
    resetAtMs: reading.resetAtMs,
    periodHours,
    noteKey: 'claude_quota.mythos_observed',
    noteAtMs: reading.observedAtMs,
  };
}
