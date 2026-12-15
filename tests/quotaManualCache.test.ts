import { afterEach, beforeEach, describe, expect, test } from 'bun:test';
import {
  MAX_HISTORY_LOOKBACK_DAYS,
  MIN_HISTORY_LOOKBACK_DAYS,
  carryForwardMissingAccounts,
  clearStoredManualQuotaSnapshots,
  extractManualQuotaSnapshot,
  historyFetchFrom,
  manualSnapshotKey,
  mergeQuotaHistoryWithSnapshots,
  omitManualQuotaSnapshots,
  pruneManualQuotaSnapshots,
  readManualQuotaSnapshots,
  writeManualQuotaSnapshots,
  type ManualQuotaSnapshot,
} from '@/features/quota/forecast/manualQuotaCache';
import {
  addLocalDays,
  buildPoolForecast,
  forecastRange,
  startOfLocalDay,
} from '@/features/quota/forecast/model';
import { buildForecastPools, hasUnrecordedForecastAccount } from '@/features/quota/forecast/pools';
import type { QuotaFileEntry } from '@/features/quota/logic';
import type { QuotaHistory, QuotaHistoryAccount } from '@/services/api/quotaHistory';
import { useQuotaStore } from '@/stores/useQuotaStore';
import type {
  AntigravityQuotaState,
  AuthFileItem,
  ClaudeQuotaState,
  CodexQuotaState,
} from '@/types';
import { buildAntigravityQuotaGroups } from '@/utils/quota';

const H = 60 * 60 * 1000;
const D = 24 * H;
const NOW = Date.UTC(2026, 11, 15, 7, 46, 0);

const makeEntry = (name: string, type: string, extra: Partial<AuthFileItem> = {}): QuotaFileEntry =>
  ({ file: { name, provider: type, ...extra } as AuthFileItem, type }) as QuotaFileEntry;

const makeAccount = (
  fileName: string,
  provider: string,
  points: { t: number; used: number; resetAt: number | null }[],
  extra: Partial<QuotaHistoryAccount> = {}
): QuotaHistoryAccount => ({
  authId: fileName,
  authIndex: '',
  fileName,
  provider,
  label: '',
  email: '',
  plan: '',
  windows: [
    {
      id: 'seven_day',
      periodSeconds: 604800,
      points,
      droppedAt: null,
    },
  ],
  ...extra,
});

const makeHistory = (accounts: QuotaHistoryAccount[], enabled = true): QuotaHistory => ({
  enabled,
  now: NOW,
  pollIntervalSeconds: 600,
  accounts,
});

function installMemoryLocalStorage() {
  const store = new Map<string, string>();
  const mockStorage = {
    getItem: (key: string) => store.get(key) ?? null,
    setItem: (key: string, value: string) => {
      store.set(key, String(value));
    },
    removeItem: (key: string) => {
      store.delete(key);
    },
    clear: () => {
      store.clear();
    },
    key: (index: number) => Array.from(store.keys())[index] ?? null,
    get length() {
      return store.size;
    },
  } as Storage;
  Object.defineProperty(globalThis, 'localStorage', {
    value: mockStorage,
    configurable: true,
    writable: true,
  });
  return store;
}

describe('history lookback and idle-account backfill', () => {
  test('fetches at least 14 days so idle Antigravity accounts stay in history', () => {
    const today = startOfLocalDay(NOW);
    const { from } = forecastRange(today);
    expect(historyFetchFrom(from, today, 1)).toBe(addLocalDays(today, -MIN_HISTORY_LOOKBACK_DAYS));
    expect(historyFetchFrom(from, today, 72)).toBe(addLocalDays(today, -MIN_HISTORY_LOOKBACK_DAYS));

    // Navigating further into the past still reaches before the visible range + burn window.
    const olderAnchor = addLocalDays(today, -21);
    const olderRange = forecastRange(olderAnchor);
    expect(historyFetchFrom(olderRange.from, today, 24)).toBe(addLocalDays(olderRange.from, -1));
  });

  test('carries forward latest retained samples for accounts absent from the recent window', () => {
    const active = makeAccount('ag-active.json', 'antigravity', [
      { t: NOW - 2 * H, used: 75, resetAt: NOW + 50 * H },
      { t: NOW - 10 * 60 * 1000, used: 81, resetAt: NOW + 50 * H },
    ]);
    const idleOld = makeAccount('ag-idle.json', 'antigravity', [
      { t: NOW - 22 * D, used: 60, resetAt: NOW - 16 * D },
      { t: NOW - 20 * D, used: 100, resetAt: NOW - 16 * D },
    ]);
    const recent = makeHistory([active]);
    const older = makeHistory([
      makeAccount('ag-active.json', 'antigravity', [
        { t: NOW - 20 * D, used: 10, resetAt: NOW - 15 * D },
      ]),
      idleOld,
    ]);

    const entries = [
      makeEntry('ag-active.json', 'antigravity'),
      makeEntry('ag-idle.json', 'antigravity'),
    ];
    expect(
      hasUnrecordedForecastAccount(
        recent,
        entries.map((entry) => ({ provider: entry.type, file: entry.file }))
      )
    ).toBe(true);

    const merged = carryForwardMissingAccounts(recent, older);
    expect(
      hasUnrecordedForecastAccount(
        merged,
        entries.map((entry) => ({ provider: entry.type, file: entry.file }))
      )
    ).toBe(false);

    // Active account keeps its recent samples; idle account carries only its newest point.
    const mergedActive = merged.accounts.find((a) => a.fileName === 'ag-active.json');
    const mergedIdle = merged.accounts.find((a) => a.fileName === 'ag-idle.json');
    expect(mergedActive?.windows[0].points).toHaveLength(2);
    expect(mergedIdle?.windows[0].points).toEqual([
      { t: NOW - 20 * D, used: 100, resetAt: NOW - 16 * D },
    ]);

    // Forecast infers 100% remaining for the idle account whose reset has passed.
    const pools = buildForecastPools(merged, entries, { planWeights: {}, showEmails: false });
    const agPool = pools.find((pool) => pool.provider === 'antigravity')!;
    expect(agPool.unrecordedCount).toBe(0);
    const forecast = buildPoolForecast(agPool.accounts, {
      now: NOW,
      from: NOW - 3 * D,
      to: NOW + 11 * D,
      burnWindowHours: 1,
      futureUsage: 'same',
      horizon: NOW + 14 * D,
      weeklyResetRouting: true,
    });
    expect(forecast.capacity).toBe(200);
    expect(forecast.remaining).toBeCloseTo(119);
  });
});

describe('manual quota snapshots', () => {
  test('extracts only the Gemini pool from an Antigravity live refresh and picks the most-used bucket', () => {
    const groups = buildAntigravityQuotaGroups({
      groups: [
        {
          displayName: 'Claude and GPT models',
          buckets: [
            {
              bucketId: 'claude-weekly',
              window: 'weekly',
              remainingFraction: 0.05,
              resetTime: new Date(NOW + 20 * H).toISOString(),
            },
          ],
        },
        {
          displayName: 'Gemini Models',
          buckets: [
            {
              bucketId: 'gemini-pro-weekly',
              window: 'weekly',
              remainingFraction: 0.9,
              resetTime: new Date(NOW + 120 * H).toISOString(),
            },
            {
              bucketId: 'gemini-flash-weekly',
              window: 'weekly',
              remainingFraction: 0.4,
              resetTime: new Date(NOW + 110 * H).toISOString(),
            },
            {
              bucketId: 'gemini-5h',
              window: '5h',
              remainingFraction: 0.75,
              resetTime: new Date(NOW + 3 * H).toISOString(),
            },
          ],
        },
      ],
    });
    const state: AntigravityQuotaState = {
      status: 'success',
      groups,
      subscription: { plan: 'Pro', tierName: 'Pro', tierId: 'g1-pro-tier' },
    };
    const file: AuthFileItem = {
      name: 'antigravity-a.json',
      auth_index: 'idx-1',
      provider: 'antigravity',
    };
    const snapshot = extractManualQuotaSnapshot('antigravity', file, state, NOW);
    expect(snapshot).toEqual({
      provider: 'antigravity',
      fileName: 'antigravity-a.json',
      authId: 'antigravity-a.json',
      authIndex: 'idx-1',
      plan: 'pro',
      windows: [
        {
          id: 'five_hour',
          periodSeconds: 18000,
          point: { t: NOW, used: 25, resetAt: NOW + 3 * H },
        },
        {
          id: 'seven_day',
          periodSeconds: 604800,
          point: { t: NOW, used: 60, resetAt: NOW + 110 * H },
        },
      ],
    });
  });

  test('extracts snapshots for Claude and Codex live refreshes', () => {
    const claudeState: ClaudeQuotaState = {
      status: 'success',
      observedAt: new Date(NOW - 1000).toISOString(),
      planType: 'plan_max20',
      windows: [
        {
          id: 'seven-day',
          label: 'Weekly',
          usedPercent: 32,
          resetLabel: '',
          resetAtMs: NOW + 40 * H,
        },
      ],
    };
    expect(
      extractManualQuotaSnapshot(
        'claude',
        { name: 'claude-a.json' } as AuthFileItem,
        claudeState,
        NOW
      )
    ).toMatchObject({
      provider: 'claude',
      plan: 'max20',
      windows: [
        {
          id: 'seven_day',
          periodSeconds: 604800,
          point: { t: NOW - 1000, used: 32, resetAt: NOW + 40 * H },
        },
      ],
    });

    const codexState: CodexQuotaState = {
      status: 'success',
      planType: 'pro',
      windows: [
        { id: 'weekly', label: 'Weekly', usedPercent: 12, resetLabel: '', resetAtMs: NOW + 80 * H },
      ],
    };
    expect(
      extractManualQuotaSnapshot('codex', { name: 'codex-a.json' } as AuthFileItem, codexState, NOW)
    ).toMatchObject({
      provider: 'codex',
      plan: 'pro',
      windows: [
        {
          id: 'seven_day',
          periodSeconds: 604800,
          point: { t: NOW, used: 12, resetAt: NOW + 80 * H },
        },
      ],
    });
  });

  test('merges manual snapshots to populate unrecorded accounts and update stale ones without overriding newer backend samples', () => {
    const active = makeAccount('ag-active.json', 'antigravity', [
      { t: NOW - H, used: 80, resetAt: NOW + 50 * H },
      { t: NOW - 10 * 60 * 1000, used: 81, resetAt: NOW + 50 * H },
    ]);
    const history = makeHistory([active]);

    const manualNew: ManualQuotaSnapshot = {
      provider: 'antigravity',
      fileName: 'ag-manual.json',
      authId: 'ag-manual.json',
      authIndex: 'idx-manual',
      plan: '',
      windows: [
        {
          id: 'seven_day',
          periodSeconds: 604800,
          point: { t: NOW, used: 0, resetAt: NOW + 159 * H },
        },
      ],
    };
    const manualFresherActive: ManualQuotaSnapshot = {
      provider: 'antigravity',
      fileName: 'ag-active.json',
      authId: 'ag-active.json',
      authIndex: '',
      plan: '',
      windows: [
        {
          id: 'seven_day',
          periodSeconds: 604800,
          point: { t: NOW, used: 85, resetAt: NOW + 50 * H },
        },
      ],
    };
    const manualStaleActive: ManualQuotaSnapshot = {
      ...manualFresherActive,
      windows: [
        {
          id: 'seven_day',
          periodSeconds: 604800,
          point: { t: NOW - 30 * 60 * 1000, used: 50, resetAt: NOW + 50 * H },
        },
      ],
    };

    // Unrecorded account joins the pool immediately; fresher manual sample appends onto active.
    const merged = mergeQuotaHistoryWithSnapshots(
      history,
      {
        [manualSnapshotKey('antigravity', 'ag-manual.json')]: manualNew,
        [manualSnapshotKey('antigravity', 'ag-active.json')]: manualFresherActive,
      },
      NOW
    )!;
    const entries = [
      makeEntry('ag-active.json', 'antigravity'),
      makeEntry('ag-manual.json', 'antigravity'),
    ];
    const pools = buildForecastPools(merged, entries, { planWeights: {}, showEmails: false });
    const agPool = pools.find((pool) => pool.provider === 'antigravity')!;
    expect(agPool.accounts).toHaveLength(2);
    expect(agPool.unrecordedCount).toBe(0);

    const forecast = buildPoolForecast(agPool.accounts, {
      now: NOW,
      from: NOW - 3 * D,
      to: NOW + 11 * D,
      burnWindowHours: 1,
      futureUsage: 'same',
      horizon: NOW + 14 * D,
      weeklyResetRouting: true,
    });
    expect(forecast.capacity).toBe(200);
    expect(forecast.remaining).toBeCloseTo(115);

    // Stale manual sample never overrides a newer backend sample.
    const untouched = mergeQuotaHistoryWithSnapshots(
      history,
      { [manualSnapshotKey('antigravity', 'ag-active.json')]: manualStaleActive },
      NOW
    );
    expect(untouched).toBe(history);

    // Disabled history stays disabled.
    const disabled = makeHistory([], false);
    expect(
      mergeQuotaHistoryWithSnapshots(
        disabled,
        { [manualSnapshotKey('antigravity', 'ag-manual.json')]: manualNew },
        NOW
      )
    ).toBe(disabled);
  });

  test('drops snapshots older than the 35-day retention window', () => {
    const expired: ManualQuotaSnapshot = {
      provider: 'antigravity',
      fileName: 'ag-old.json',
      authId: 'ag-old.json',
      authIndex: '',
      plan: '',
      windows: [
        {
          id: 'seven_day',
          periodSeconds: 604800,
          point: { t: NOW - (MAX_HISTORY_LOOKBACK_DAYS + 1) * D, used: 10, resetAt: NOW - 30 * D },
        },
      ],
    };
    const history = makeHistory([]);
    expect(
      mergeQuotaHistoryWithSnapshots(
        history,
        { [manualSnapshotKey('antigravity', 'ag-old.json')]: expired },
        NOW
      )
    ).toBe(history);
  });
});

describe('manual snapshot storage and store isolation', () => {
  const originalLocalStorage = Object.getOwnPropertyDescriptor(globalThis, 'localStorage');

  beforeEach(() => {
    installMemoryLocalStorage();
    useQuotaStore.getState().clearQuotaCache();
    useQuotaStore.getState().clearManualQuotaSnapshots();
  });

  afterEach(() => {
    clearStoredManualQuotaSnapshots();
    if (originalLocalStorage) {
      Object.defineProperty(globalThis, 'localStorage', originalLocalStorage);
    }
  });

  const sampleSnapshot = (fileName: string): ManualQuotaSnapshot => ({
    provider: 'antigravity',
    fileName,
    authId: fileName,
    authIndex: '',
    plan: '',
    windows: [
      {
        id: 'seven_day',
        periodSeconds: 604800,
        point: { t: Date.now(), used: 0, resetAt: Date.now() + 100 * H },
      },
    ],
  });

  test('scopes persisted snapshots to apiBase and clears on backend switch or logout', () => {
    const snap = sampleSnapshot('ag-1.json');
    writeManualQuotaSnapshots('https://proxy-a.example.com/', {
      [manualSnapshotKey('antigravity', 'ag-1.json')]: snap,
    });

    // Same backend (normalized) restores across reload.
    useQuotaStore.getState().syncManualQuotaApiBase('https://proxy-a.example.com');
    expect(Object.keys(useQuotaStore.getState().manualQuotaSnapshots)).toEqual([
      'antigravity:ag-1.json',
    ]);

    // Switching to another backend never leaks snapshots from proxy-a.
    expect(readManualQuotaSnapshots('https://proxy-b.example.com')).toEqual({});
    useQuotaStore.getState().syncManualQuotaApiBase('https://proxy-b.example.com');
    expect(useQuotaStore.getState().manualQuotaSnapshots).toEqual({});

    // Recording and then clearing on logout removes both memory and storage.
    useQuotaStore.getState().recordManualQuotaSnapshot('https://proxy-b.example.com', snap);
    expect(Object.keys(readManualQuotaSnapshots('https://proxy-b.example.com'))).toEqual([
      'antigravity:ag-1.json',
    ]);
    useQuotaStore.getState().clearManualQuotaSnapshots();
    expect(useQuotaStore.getState().manualQuotaSnapshots).toEqual({});
    expect(readManualQuotaSnapshots('https://proxy-b.example.com')).toEqual({});
  });

  test('prunes deleted files and removes invalidated credentials', () => {
    const a = sampleSnapshot('ag-a.json');
    const b = sampleSnapshot('ag-b.json');
    useQuotaStore.getState().recordManualQuotaSnapshot('https://proxy-a.example.com', a);
    useQuotaStore.getState().recordManualQuotaSnapshot('https://proxy-a.example.com', b);

    useQuotaStore.getState().clearQuotaCache(['ag-a.json']);
    expect(Object.keys(useQuotaStore.getState().manualQuotaSnapshots)).toEqual([
      'antigravity:ag-b.json',
    ]);
    expect(Object.keys(readManualQuotaSnapshots('https://proxy-a.example.com'))).toEqual([
      'antigravity:ag-b.json',
    ]);

    const omitted = omitManualQuotaSnapshots({ k1: a, k2: b }, ['ag-b.json']);
    expect(Object.keys(omitted)).toEqual(['k1']);
    const pruned = pruneManualQuotaSnapshots({ k1: a, k2: b }, new Set(['ag-a.json']));
    expect(Object.keys(pruned)).toEqual(['k1']);
  });
});
