/**
 * Browser-side cache for manual quota refreshes and history lookback helpers.
 *
 * Under Antigravity's single-account policy the backend collector only polls the
 * active credential, so idle accounts may have their last recorded sample days or
 * weeks ago — or have never been polled yet. This module keeps lookback ranges wide
 * enough to find retained samples and lets manual quota refreshes update the forecast
 * graph and account rows immediately (and survive reloads for the same backend).
 *
 * React-free and never stores secrets, tokens, or emails in browser storage.
 */

import type {
  QuotaHistory,
  QuotaHistoryAccount,
  QuotaHistoryPoint,
  QuotaHistoryWindow,
} from '@/services/api/quotaHistory';
import { optionalLocalStorage } from '@/services/storage/optionalLocalStorage';
import type {
  AntigravityQuotaBucket,
  AntigravityQuotaGroup,
  AntigravityQuotaState,
  AuthFileItem,
  ClaudeQuotaState,
  CodexQuotaState,
} from '@/types';
import { normalizeAuthIndex } from '@/utils/authIndex';
import { normalizeApiBase } from '@/utils/connection';
import { isRecord } from '@/utils/helpers';
import { DAY_MS } from '@/utils/time/durations';
import { parseTimestampMs } from '@/utils/timestamp';
import { addLocalDays } from './model';
import { FORECAST_PROVIDERS, FORECAST_WINDOW_ID, type ForecastProvider } from './pools';

/**
 * Minimum history lookback (days) so idle accounts under single-account policies
 * keep their last recorded sample and weekly reset cadence. Matches the backend
 * default range for `GET /quota/history` (14 days).
 */
export const MIN_HISTORY_LOOKBACK_DAYS = 14;

/** Matches the backend's 35-day `quotaHistoryRetention` store window. */
export const MAX_HISTORY_LOOKBACK_DAYS = 35;

const MANUAL_SNAPSHOT_STORAGE_KEY = 'quota.manualSnapshots.v1';
const FIVE_HOUR_SECONDS = 5 * 60 * 60;
const SEVEN_DAY_SECONDS = 7 * 24 * 60 * 60;
const MAX_SNAPSHOT_AGE_MS = MAX_HISTORY_LOOKBACK_DAYS * DAY_MS;

export type ManualQuotaWindowId = 'five_hour' | 'seven_day';

export type ManualQuotaWindow = {
  id: ManualQuotaWindowId;
  periodSeconds: number;
  point: QuotaHistoryPoint;
};

export type ManualQuotaSnapshot = {
  provider: ForecastProvider;
  fileName: string;
  authId: string;
  authIndex: string;
  plan: string;
  windows: ManualQuotaWindow[];
};

type StoredManualSnapshots = {
  apiBase: string;
  entries: Record<string, ManualQuotaSnapshot>;
};

const clampPercent = (value: number): number => Math.min(100, Math.max(0, value));
const roundPercent = (value: number): number => Math.round(clampPercent(value) * 100) / 100;
const finiteNumber = (value: unknown): value is number =>
  typeof value === 'number' && Number.isFinite(value);

export const isForecastProvider = (provider: string): provider is ForecastProvider =>
  (FORECAST_PROVIDERS as readonly string[]).includes(provider);

export const manualSnapshotKey = (provider: ForecastProvider, fileName: string): string =>
  `${provider}:${fileName}`;

/**
 * Earliest timestamp to request from `GET /quota/history` for the forecast chart.
 * Covers both the visible chart + burn window and at least `MIN_HISTORY_LOOKBACK_DAYS`
 * so idle Antigravity accounts retain their latest recorded sample and reset instant.
 */
export const historyFetchFrom = (
  rangeFrom: number,
  today: number,
  burnWindowHours: number
): number => {
  const burnDays = Math.ceil(burnWindowHours / 24);
  const chartFrom = addLocalDays(Math.min(rangeFrom, addLocalDays(today, -1)), -burnDays);
  return Math.min(chartFrom, addLocalDays(today, -MIN_HISTORY_LOOKBACK_DAYS));
};

const matchesAccountIdentity = (
  account: Pick<QuotaHistoryAccount, 'provider' | 'fileName' | 'authId' | 'authIndex'>,
  candidate: Pick<QuotaHistoryAccount, 'provider' | 'fileName' | 'authId' | 'authIndex'>
): boolean =>
  account.provider === candidate.provider &&
  ((account.fileName !== '' &&
    candidate.fileName !== '' &&
    account.fileName === candidate.fileName) ||
    (account.authId !== '' &&
      (account.authId === candidate.authId || account.authId === candidate.fileName)) ||
    (candidate.authId !== '' && candidate.authId === account.fileName) ||
    (account.authIndex !== '' &&
      candidate.authIndex !== '' &&
      account.authIndex === candidate.authIndex));

const hasForecastPoints = (account: QuotaHistoryAccount): boolean =>
  account.windows.some(
    (window) =>
      window.id === FORECAST_WINDOW_ID && window.droppedAt === null && window.points.length > 0
  );

const compactAccountLatest = (account: QuotaHistoryAccount): QuotaHistoryAccount => ({
  ...account,
  windows: account.windows
    .filter((window) => window.droppedAt === null && window.points.length > 0)
    .map((window) => ({
      ...window,
      points: [window.points[window.points.length - 1]],
    })),
});

/**
 * Carries forward the latest recorded point of each window from an older backfill
 * slice for accounts that have no weekly samples in `recent` (for example an idle
 * Antigravity account whose last sample was 15-35 days ago).
 */
export function carryForwardMissingAccounts(
  recent: QuotaHistory,
  older: QuotaHistory
): QuotaHistory {
  if (older.accounts.length === 0) return recent;
  const accounts = recent.accounts.map((account) => ({
    ...account,
    windows: account.windows.map((window) => ({ ...window, points: [...window.points] })),
  }));
  let changed = false;

  for (const oldAccount of older.accounts) {
    if (!hasForecastPoints(oldAccount)) continue;
    const existingIndex = accounts.findIndex((candidate) =>
      matchesAccountIdentity(candidate, oldAccount)
    );
    if (existingIndex === -1) {
      const compact = compactAccountLatest(oldAccount);
      if (compact.windows.length > 0) {
        accounts.push(compact);
        changed = true;
      }
      continue;
    }
    const existing = accounts[existingIndex];
    if (hasForecastPoints(existing)) continue;
    const compact = compactAccountLatest(oldAccount);
    for (const oldWindow of compact.windows) {
      const existingWindow = existing.windows.find((w) => w.id === oldWindow.id);
      if (!existingWindow) {
        existing.windows.push(oldWindow);
        changed = true;
      } else if (existingWindow.points.length === 0 && existingWindow.droppedAt === null) {
        existingWindow.points = [...oldWindow.points];
        changed = true;
      }
    }
    if (!existing.plan && oldAccount.plan) {
      existing.plan = oldAccount.plan;
      changed = true;
    }
  }

  return changed ? { ...recent, accounts } : recent;
}

const isGeminiBucket = (group: AntigravityQuotaGroup, bucket: AntigravityQuotaBucket): boolean =>
  /^gemini/i.test(group.id) ||
  group.label.trim().toLowerCase() === 'gemini models' ||
  bucket.id.trim().toLowerCase().startsWith('gemini-');

const antigravityWindowMeta = (
  bucket: AntigravityQuotaBucket
): { id: ManualQuotaWindowId; periodSeconds: number } | null => {
  if (bucket.periodHours === 5) return { id: 'five_hour', periodSeconds: FIVE_HOUR_SECONDS };
  if (bucket.periodHours === 24 * 7) return { id: 'seven_day', periodSeconds: SEVEN_DAY_SECONDS };
  switch ((bucket.window ?? '').trim().toLowerCase()) {
    case '5h':
    case 'five-hour':
    case 'five_hour':
      return { id: 'five_hour', periodSeconds: FIVE_HOUR_SECONDS };
    case 'weekly':
    case 'week':
      return { id: 'seven_day', periodSeconds: SEVEN_DAY_SECONDS };
    default:
      return null;
  }
};

const normalizePlanSlug = (raw: string | null | undefined): string => {
  const value = (raw ?? '').trim().toLowerCase();
  if (!value) return '';
  return value.startsWith('plan_') ? value.slice(5) : value;
};

/**
 * Extracts a forecast-compatible snapshot from a live quota refresh result.
 * For Antigravity, only the Gemini pool is read (matching the backend collector);
 * when several Gemini buckets share a window length, the most-used one binds.
 */
export function extractManualQuotaSnapshot(
  provider: string,
  file: AuthFileItem,
  quota: unknown,
  observedAtMs: number = Date.now()
): ManualQuotaSnapshot | null {
  if (!isForecastProvider(provider)) return null;
  const state = quota as { status?: string } | undefined;
  if (!state || state.status !== 'success') return null;

  const fileName = String(file.name ?? '').trim();
  const authId = String(file.id ?? fileName).trim() || fileName;
  const authIndex = normalizeAuthIndex(file['auth_index'] ?? file.authIndex) ?? '';
  if (!fileName && !authId) return null;

  const windows: ManualQuotaWindow[] = [];
  let plan = '';

  if (provider === 'antigravity') {
    const ag = quota as AntigravityQuotaState;
    const byId = new Map<ManualQuotaWindowId, ManualQuotaWindow>();
    for (const group of ag.groups ?? []) {
      for (const bucket of group.buckets ?? []) {
        if (!isGeminiBucket(group, bucket)) continue;
        if (!finiteNumber(bucket.remainingFraction)) continue;
        const meta = antigravityWindowMeta(bucket);
        if (!meta) continue;
        const used = roundPercent((1 - bucket.remainingFraction) * 100);
        const resetAt =
          finiteNumber(bucket.resetAtMs) && bucket.resetAtMs > 0 ? bucket.resetAtMs : null;
        const existing = byId.get(meta.id);
        if (!existing || used > existing.point.used) {
          byId.set(meta.id, {
            id: meta.id,
            periodSeconds: meta.periodSeconds,
            point: { t: observedAtMs, used, resetAt },
          });
        }
      }
    }
    const fiveHour = byId.get('five_hour');
    const sevenDay = byId.get('seven_day');
    if (fiveHour) windows.push(fiveHour);
    if (sevenDay) windows.push(sevenDay);
    plan = normalizePlanSlug(ag.subscription?.plan);
  } else if (provider === 'claude') {
    const claude = quota as ClaudeQuotaState;
    const parsedObserved = parseTimestampMs(claude.observedAt);
    const t = Number.isFinite(parsedObserved) ? parsedObserved : observedAtMs;
    const map: Record<string, { id: ManualQuotaWindowId; periodSeconds: number }> = {
      'five-hour': { id: 'five_hour', periodSeconds: FIVE_HOUR_SECONDS },
      'seven-day': { id: 'seven_day', periodSeconds: SEVEN_DAY_SECONDS },
    };
    for (const window of claude.windows ?? []) {
      const meta = map[window.id];
      if (!meta || !finiteNumber(window.usedPercent)) continue;
      windows.push({
        id: meta.id,
        periodSeconds: meta.periodSeconds,
        point: {
          t,
          used: roundPercent(window.usedPercent),
          resetAt: finiteNumber(window.resetAtMs) && window.resetAtMs > 0 ? window.resetAtMs : null,
        },
      });
    }
    plan = normalizePlanSlug(claude.planType);
  } else if (provider === 'codex') {
    const codex = quota as CodexQuotaState;
    const map: Record<string, { id: ManualQuotaWindowId; periodSeconds: number }> = {
      'five-hour': { id: 'five_hour', periodSeconds: FIVE_HOUR_SECONDS },
      weekly: { id: 'seven_day', periodSeconds: SEVEN_DAY_SECONDS },
    };
    for (const window of codex.windows ?? []) {
      const meta = map[window.id];
      if (!meta || !finiteNumber(window.usedPercent)) continue;
      windows.push({
        id: meta.id,
        periodSeconds: meta.periodSeconds,
        point: {
          t: observedAtMs,
          used: roundPercent(window.usedPercent),
          resetAt: finiteNumber(window.resetAtMs) && window.resetAtMs > 0 ? window.resetAtMs : null,
        },
      });
    }
    plan = normalizePlanSlug(codex.planType);
  }

  if (windows.length === 0) return null;
  return { provider, fileName, authId, authIndex, plan, windows };
}

const isFreshWindow = (window: ManualQuotaWindow, nowMs: number): boolean =>
  nowMs - window.point.t <= MAX_SNAPSHOT_AGE_MS;

/**
 * Merges cached manual quota refreshes into the backend's `QuotaHistory`.
 *
 * - Never fabricates history when `history` is missing or disabled.
 * - Appends a manual sample onto an existing account only when it is strictly newer
 *   than the backend's latest recorded sample for that window.
 * - Adds an account that has no backend samples yet so it joins the forecast pool
 *   and account rows immediately.
 */
export function mergeQuotaHistoryWithSnapshots(
  history: QuotaHistory | null,
  snapshots: Record<string, ManualQuotaSnapshot>,
  nowMs: number = Date.now()
): QuotaHistory | null {
  if (!history || !history.enabled) return history;
  const list = Object.values(snapshots)
    .map((snapshot) => ({
      ...snapshot,
      windows: snapshot.windows.filter((window) => isFreshWindow(window, nowMs)),
    }))
    .filter((snapshot) => snapshot.windows.length > 0);
  if (list.length === 0) return history;

  const accounts: QuotaHistoryAccount[] = history.accounts.map((account) => ({
    ...account,
    windows: account.windows.map((window) => ({ ...window, points: [...window.points] })),
  }));
  let changed = false;

  for (const snapshot of list) {
    const existing = accounts.find((account) => matchesAccountIdentity(account, snapshot));
    if (!existing) {
      const earliestT = Math.min(...snapshot.windows.map((window) => window.point.t));
      accounts.push({
        authId: snapshot.authId || snapshot.fileName,
        authIndex: snapshot.authIndex,
        fileName: snapshot.fileName,
        provider: snapshot.provider,
        label: '',
        email: '',
        plan: snapshot.plan,
        plans: snapshot.plan ? [{ t: earliestT, plan: snapshot.plan }] : [],
        windows: snapshot.windows.map((window): QuotaHistoryWindow => ({
          id: window.id,
          periodSeconds: window.periodSeconds,
          points: [window.point],
          droppedAt: null,
        })),
        routing: null,
        resetGrants: null,
      });
      changed = true;
      continue;
    }

    for (const snapWindow of snapshot.windows) {
      const existingWindow = existing.windows.find((candidate) => candidate.id === snapWindow.id);
      if (!existingWindow) {
        existing.windows.push({
          id: snapWindow.id,
          periodSeconds: snapWindow.periodSeconds,
          points: [snapWindow.point],
          droppedAt: null,
        });
        changed = true;
        continue;
      }
      if (existingWindow.droppedAt !== null && snapWindow.point.t <= existingWindow.droppedAt) {
        continue;
      }
      const latest = existingWindow.points[existingWindow.points.length - 1];
      if (!latest || snapWindow.point.t > latest.t) {
        existingWindow.points.push(snapWindow.point);
        if (existingWindow.droppedAt !== null) existingWindow.droppedAt = null;
        if (!existingWindow.periodSeconds) existingWindow.periodSeconds = snapWindow.periodSeconds;
        changed = true;
      }
    }
    if (!existing.plan && snapshot.plan) {
      existing.plan = snapshot.plan;
      changed = true;
    }
  }

  return changed ? { ...history, accounts } : history;
}

const sanitizeWindow = (raw: unknown, nowMs: number): ManualQuotaWindow | null => {
  if (!isRecord(raw)) return null;
  if (raw.id !== 'five_hour' && raw.id !== 'seven_day') return null;
  const periodSeconds =
    finiteNumber(raw.periodSeconds) && raw.periodSeconds > 0
      ? raw.periodSeconds
      : raw.id === 'five_hour'
        ? FIVE_HOUR_SECONDS
        : SEVEN_DAY_SECONDS;
  if (!isRecord(raw.point)) return null;
  const t = finiteNumber(raw.point.t) ? raw.point.t : null;
  const used = finiteNumber(raw.point.used) ? clampPercent(raw.point.used) : null;
  if (t === null || used === null) return null;
  if (nowMs - t > MAX_SNAPSHOT_AGE_MS) return null;
  const resetAt =
    finiteNumber(raw.point.resetAt) && raw.point.resetAt > 0 ? raw.point.resetAt : null;
  return { id: raw.id, periodSeconds, point: { t, used, resetAt } };
};

const sanitizeSnapshot = (raw: unknown, nowMs: number): ManualQuotaSnapshot | null => {
  if (!isRecord(raw)) return null;
  const provider = typeof raw.provider === 'string' ? raw.provider.trim().toLowerCase() : '';
  if (!isForecastProvider(provider)) return null;
  const fileName = typeof raw.fileName === 'string' ? raw.fileName.trim() : '';
  const authId = typeof raw.authId === 'string' ? raw.authId.trim() : fileName;
  const authIndex = typeof raw.authIndex === 'string' ? raw.authIndex.trim() : '';
  const plan = typeof raw.plan === 'string' ? raw.plan.trim().toLowerCase() : '';
  if (!fileName && !authId) return null;
  const windows = (Array.isArray(raw.windows) ? raw.windows : [])
    .map((item) => sanitizeWindow(item, nowMs))
    .filter((item): item is ManualQuotaWindow => item !== null);
  if (windows.length === 0) return null;
  return { provider, fileName, authId, authIndex, plan, windows };
};

export const readManualQuotaSnapshots = (
  apiBase: string,
  nowMs: number = Date.now()
): Record<string, ManualQuotaSnapshot> => {
  const normalizedBase = normalizeApiBase(apiBase);
  if (!normalizedBase) return {};
  try {
    const raw = optionalLocalStorage.getItem(MANUAL_SNAPSHOT_STORAGE_KEY);
    if (!raw) return {};
    const parsed = JSON.parse(raw) as unknown;
    if (!isRecord(parsed) || typeof parsed.apiBase !== 'string') return {};
    if (normalizeApiBase(parsed.apiBase) !== normalizedBase) return {};
    if (!isRecord(parsed.entries)) return {};
    const out: Record<string, ManualQuotaSnapshot> = {};
    for (const [key, value] of Object.entries(parsed.entries)) {
      const sanitized = sanitizeSnapshot(value, nowMs);
      if (sanitized) out[key] = sanitized;
    }
    return out;
  } catch {
    return {};
  }
};

export const writeManualQuotaSnapshots = (
  apiBase: string,
  snapshots: Record<string, ManualQuotaSnapshot>
): void => {
  const normalizedBase = normalizeApiBase(apiBase);
  if (!normalizedBase) return;
  try {
    if (Object.keys(snapshots).length === 0) {
      optionalLocalStorage.removeItem(MANUAL_SNAPSHOT_STORAGE_KEY);
      return;
    }
    const payload: StoredManualSnapshots = { apiBase: normalizedBase, entries: snapshots };
    optionalLocalStorage.setItem(MANUAL_SNAPSHOT_STORAGE_KEY, JSON.stringify(payload));
  } catch {
    // Ignore storage quota or restricted-environment errors.
  }
};

export const clearStoredManualQuotaSnapshots = (): void => {
  try {
    optionalLocalStorage.removeItem(MANUAL_SNAPSHOT_STORAGE_KEY);
  } catch {
    // ignore
  }
};

export const omitManualQuotaSnapshots = (
  snapshots: Record<string, ManualQuotaSnapshot>,
  names: readonly string[]
): Record<string, ManualQuotaSnapshot> => {
  if (names.length === 0) return snapshots;
  const removed = new Set(names);
  const keysToDelete = Object.entries(snapshots)
    .filter(([, snapshot]) => removed.has(snapshot.fileName) || removed.has(snapshot.authId))
    .map(([key]) => key);
  if (keysToDelete.length === 0) return snapshots;
  const next = { ...snapshots };
  keysToDelete.forEach((key) => delete next[key]);
  return next;
};

export const pruneManualQuotaSnapshots = (
  snapshots: Record<string, ManualQuotaSnapshot>,
  survivorFileNames: ReadonlySet<string>,
  nowMs: number = Date.now()
): Record<string, ManualQuotaSnapshot> => {
  let changed = false;
  const next: Record<string, ManualQuotaSnapshot> = {};
  for (const [key, snapshot] of Object.entries(snapshots)) {
    if (!survivorFileNames.has(snapshot.fileName)) {
      changed = true;
      continue;
    }
    const freshWindows = snapshot.windows.filter((window) => isFreshWindow(window, nowMs));
    if (freshWindows.length === 0) {
      changed = true;
      continue;
    }
    if (freshWindows.length !== snapshot.windows.length) {
      changed = true;
      next[key] = { ...snapshot, windows: freshWindows };
    } else {
      next[key] = snapshot;
    }
  }
  return changed ? next : snapshots;
};
