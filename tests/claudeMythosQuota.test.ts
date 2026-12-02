import { afterEach, beforeEach, describe, expect, spyOn, test } from 'bun:test';
import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { I18nextProvider } from 'react-i18next';
import type { TFunction } from 'i18next';
import i18n from '@/i18n';
import { apiCallApi, type ApiCallResult } from '@/services/api/apiCall';
import { normalizeAuthFilesResponse } from '@/services/api/authFiles';
import { normalizeAuthFileModelQuotas } from '@/services/api/authFileModelQuotas';
import { apiClient } from '@/services/api/client';
import { CLAUDE_CONFIG } from '@/features/quota/providers/claude/data';
import { ClaudeQuotaBody } from '@/features/quota/providers/claude/ClaudeQuotaBody';
import {
  CLAUDE_MYTHOS_MODEL_LIST_TTL_MS,
  CLAUDE_MYTHOS_WINDOW_ID,
  claudeMythosModelSource,
  clearClaudeMythosModelCache,
  credentialListsMythos,
  resolveClaudeMythosWindow,
} from '@/features/quota/providers/claude/mythos';
import { QUOTA_CLASS_KEYS, bindQuotaClasses } from '@/features/quota/types';
import type { AuthFileItem, ClaudeQuotaState } from '@/types';
import { CLAUDE_USAGE_URL, formatInstantShort, formatQuotaResetTime } from '@/utils/quota';

const t = ((key: string) => key) as TFunction;
const now = Date.parse('2026-12-02T17:20:00Z');
const weekReset = 1796547600; // 2026-12-06T09:00:00Z
const weekResetMs = weekReset * 1000;

/** The credential list as the server sends it: canonical header names, RFC 3339 times. */
const serverModelQuotas = (entries: Record<string, [string, Record<string, string>]>) =>
  Object.fromEntries(
    Object.entries(entries).map(([model, [observedAt, signals]]) => [
      model,
      { observed_at: observedAt, signals },
    ])
  );

const mythosRejected = {
  'Anthropic-Ratelimit-Unified-7d-Reset': String(weekReset),
  'Anthropic-Ratelimit-Unified-7d-Status': 'allowed',
  'Anthropic-Ratelimit-Unified-7d-Utilization': '0.61',
  'Anthropic-Ratelimit-Unified-7d_oi-Reset': String(weekReset),
  'Anthropic-Ratelimit-Unified-7d_oi-Status': 'rejected',
  'Anthropic-Ratelimit-Unified-7d_oi-Surpassed-Threshold': '1.0',
  'Anthropic-Ratelimit-Unified-7d_oi-Utilization': '1.0',
  'Anthropic-Ratelimit-Unified-Representative-Claim': 'seven_day_overage_included',
  'Retry-After': '315763',
};

const fileWith = (entries: Record<string, [string, Record<string, string>]>) => ({
  modelQuotas: normalizeAuthFileModelQuotas(serverModelQuotas(entries)),
});

describe('model_quotas normalization', () => {
  test('keeps per-model observations on the credential with lower-cased header names', () => {
    const response = normalizeAuthFilesResponse({
      files: [
        {
          name: 'claude-a.json',
          type: 'claude',
          auth_index: 'a1',
          model_quotas: serverModelQuotas({
            'claude-mythos-5-2': ['2026-12-02T09:17:16.491132006-08:00', mythosRejected],
          }),
        },
      ],
    });
    const observation = response.files[0].modelQuotas?.['claude-mythos-5-2'];
    expect(observation?.observedAtMs).toBe(Date.parse('2026-12-02T17:17:16.491Z'));
    expect(observation?.signals['anthropic-ratelimit-unified-7d_oi-utilization']).toBe('1.0');
    expect(observation?.signals['retry-after']).toBe('315763');
  });

  test('drops observations without signals and reports an empty map as absent', () => {
    expect(
      normalizeAuthFileModelQuotas({
        'claude-opus-5-5': { observed_at: '2026-12-02T09:00:00Z', signals: {} },
        'claude-haiku-5-5': { observed_at: '2026-12-02T09:00:00Z' },
        '': { signals: { a: 'b' } },
      })
    ).toBeUndefined();
    expect(normalizeAuthFileModelQuotas(null)).toBeUndefined();
    expect(normalizeAuthFileModelQuotas(['claude-mythos-5-2'])).toBeUndefined();
    const response = normalizeAuthFilesResponse({
      files: [{ name: 'claude-b.json', type: 'claude' }],
    });
    expect(response.files[0].modelQuotas).toBeUndefined();
  });
});

describe('Claude Mythos window', () => {
  test('reads the scoped window a Mythos reply names, not the account week', () => {
    const window = resolveClaudeMythosWindow(
      fileWith({ 'claude-mythos-5-2': ['2026-12-02T17:17:16Z', mythosRejected] }),
      true,
      now,
      t
    );
    expect(window).toEqual({
      id: CLAUDE_MYTHOS_WINDOW_ID,
      label: 'claude_quota.seven_day_mythos',
      labelKey: 'claude_quota.seven_day_mythos',
      usedPercent: 100,
      resetLabel: formatQuotaResetTime(new Date(weekResetMs).toISOString()),
      resetAtMs: weekResetMs,
      periodHours: 24 * 7,
      noteKey: 'claude_quota.mythos_observed',
      noteAtMs: Date.parse('2026-12-02T17:17:16Z'),
    });
  });

  test('ignores the account week even when it is more used than the scoped window', () => {
    const window = resolveClaudeMythosWindow(
      fileWith({
        'claude-mythos-5-2': [
          '2026-12-02T17:17:16Z',
          {
            'Anthropic-Ratelimit-Unified-7d-Utilization': '0.90',
            'Anthropic-Ratelimit-Unified-7d-Reset': String(weekReset),
            'Anthropic-Ratelimit-Unified-7d_oi-Utilization': '0.30',
            'Anthropic-Ratelimit-Unified-7d_oi-Reset': String(weekReset),
          },
        ],
      }),
      true,
      now,
      t
    );
    expect(window?.usedPercent).toBe(30);
  });

  test('treats a rejected window as used up even below 100%', () => {
    const window = resolveClaudeMythosWindow(
      fileWith({
        'claude-mythos-5-2': [
          '2026-12-02T17:17:16Z',
          {
            'Anthropic-Ratelimit-Unified-7d_oi-Utilization': '0.42',
            'Anthropic-Ratelimit-Unified-7d_oi-Status': 'allowed',
            'Anthropic-Ratelimit-Unified-7d_oi-Reset': String(weekReset),
          },
        ],
      }),
      true,
      now,
      t
    );
    expect(window?.usedPercent).toBe(42);

    const rejected = resolveClaudeMythosWindow(
      fileWith({
        'claude-mythos-5-2': [
          '2026-12-02T17:17:16Z',
          {
            'Anthropic-Ratelimit-Unified-7d_oi-Utilization': '0.97',
            'Anthropic-Ratelimit-Unified-7d_oi-Status': 'rejected',
            'Anthropic-Ratelimit-Unified-7d_oi-Reset': String(weekReset),
          },
        ],
      }),
      true,
      now,
      t
    );
    expect(rejected?.usedPercent).toBe(100);
  });

  test('a newer reply of another model on the same window refreshes the reading', () => {
    const window = resolveClaudeMythosWindow(
      fileWith({
        'claude-mythos-5-2': [
          '2026-12-02T08:00:00Z',
          {
            'Anthropic-Ratelimit-Unified-7d_oi-Utilization': '0.20',
            'Anthropic-Ratelimit-Unified-7d_oi-Reset': String(weekReset),
          },
        ],
        'claude-fable-5-2': [
          '2026-12-02T17:10:11Z',
          {
            'Anthropic-Ratelimit-Unified-7d-Utilization': '0.41',
            'Anthropic-Ratelimit-Unified-7d_oi-Utilization': '0.67',
            'Anthropic-Ratelimit-Unified-7d_oi-Reset': String(weekReset),
          },
        ],
        'claude-opus-5-5': [
          '2026-12-02T17:19:00Z',
          { 'Anthropic-Ratelimit-Unified-7d-Utilization': '0.42' },
        ],
      }),
      true,
      now,
      t
    );
    expect(window?.usedPercent).toBe(67);
    expect(window?.noteAtMs).toBe(Date.parse('2026-12-02T17:10:11Z'));
  });

  test('uses the account week when Mythos replies name no scoped window', () => {
    const window = resolveClaudeMythosWindow(
      fileWith({
        'claude-mythos-5-2': [
          '2026-12-02T17:00:00Z',
          {
            'Anthropic-Ratelimit-Unified-5h-Utilization': '0.90',
            'Anthropic-Ratelimit-Unified-7d-Utilization': '0.30',
            'Anthropic-Ratelimit-Unified-7d-Reset': String(weekReset),
          },
        ],
      }),
      true,
      now,
      t
    );
    expect(window?.usedPercent).toBe(30);
    expect(window?.periodHours).toBe(24 * 7);
  });

  test('a credential that lists Mythos but has no reply on record shows an unknown row', () => {
    const window = resolveClaudeMythosWindow({}, true, now, t);
    expect(window).toMatchObject({
      id: CLAUDE_MYTHOS_WINDOW_ID,
      usedPercent: null,
      resetAtMs: null,
      noteKey: 'claude_quota.mythos_not_observed',
    });
  });

  test('the model list decides availability; a reply on record only stands in when it is unknown', () => {
    const file = fileWith({ 'claude-mythos-5-2': ['2026-12-02T17:17:16Z', mythosRejected] });
    expect(resolveClaudeMythosWindow(file, false, now, t)).toBeNull();
    expect(resolveClaudeMythosWindow(file, null, now, t)?.id).toBe(CLAUDE_MYTHOS_WINDOW_ID);
    expect(resolveClaudeMythosWindow({}, null, now, t)).toBeNull();
    expect(
      resolveClaudeMythosWindow(
        fileWith({
          'claude-fable-5-2': [
            '2026-12-02T17:10:11Z',
            { 'Anthropic-Ratelimit-Unified-7d_oi-Utilization': '0.67' },
          ],
        }),
        null,
        now,
        t
      )
    ).toBeNull();
  });

  test('a window that reset after the last reply shows as unused, with the reset time', () => {
    const window = resolveClaudeMythosWindow(
      fileWith({ 'claude-mythos-5-2': ['2026-12-02T17:17:16Z', mythosRejected] }),
      true,
      weekResetMs + 60_000,
      t
    );
    expect(window).toMatchObject({
      usedPercent: 0,
      resetLabel: '-',
      resetAtMs: null,
      noteKey: 'claude_quota.mythos_reset_since',
      noteAtMs: weekResetMs,
    });
  });
});

describe('Mythos model list cache', () => {
  const original = claudeMythosModelSource.listModelIds;
  let calls: string[] = [];
  let models: string[] = [];
  let fail = false;

  beforeEach(() => {
    clearClaudeMythosModelCache();
    calls = [];
    models = ['claude-opus-5-5', 'claude-mythos-5-2'];
    fail = false;
    claudeMythosModelSource.listModelIds = async (name) => {
      calls.push(name);
      if (fail) throw new Error('offline');
      return models;
    };
  });

  afterEach(() => {
    claudeMythosModelSource.listModelIds = original;
    clearClaudeMythosModelCache();
  });

  test('reads a credential model list once per TTL', async () => {
    expect(await credentialListsMythos('claude-a.json', now)).toBe(true);
    models = ['claude-opus-5-5'];
    expect(await credentialListsMythos('claude-a.json', now + 1000)).toBe(true);
    expect(calls).toEqual(['claude-a.json']);
    expect(
      await credentialListsMythos('claude-a.json', now + CLAUDE_MYTHOS_MODEL_LIST_TTL_MS + 1)
    ).toBe(false);
    expect(calls).toHaveLength(2);
  });

  test('does not cache a failed read', async () => {
    fail = true;
    expect(await credentialListsMythos('claude-a.json', now)).toBeNull();
    fail = false;
    expect(await credentialListsMythos('claude-a.json', now)).toBe(true);
    expect(calls).toHaveLength(2);
  });

  test('never reuses another connection answer', async () => {
    const revision = spyOn(apiClient, 'getConnectionRevision').mockReturnValue(1);
    try {
      expect(await credentialListsMythos('claude-a.json', now)).toBe(true);
      revision.mockReturnValue(2);
      models = [];
      expect(await credentialListsMythos('claude-a.json', now)).toBe(false);
      expect(calls).toHaveLength(2);
    } finally {
      revision.mockRestore();
    }
  });
});

describe('Claude quota fetch with Mythos', () => {
  const originalRequest = apiCallApi.request;
  const originalList = claudeMythosModelSource.listModelIds;
  const usage = {
    seven_day: { utilization: 61, resets_at: '2026-12-06T08:59:59.945967+00:00' },
    limits: [
      {
        kind: 'weekly_scoped',
        group: 'weekly',
        percent: 100,
        resets_at: '2026-12-06T08:59:59.946242+00:00',
        is_active: true,
        scope: { model: { id: null, display_name: 'Fable' } },
      },
    ],
  };
  const result = (statusCode: number, body: unknown): ApiCallResult => ({
    statusCode,
    header: {},
    body,
    bodyText: JSON.stringify(body),
  });

  beforeEach(() => {
    clearClaudeMythosModelCache();
    apiCallApi.request = async (request) =>
      request.url === CLAUDE_USAGE_URL ? result(200, usage) : result(503, null);
  });

  afterEach(() => {
    apiCallApi.request = originalRequest;
    claudeMythosModelSource.listModelIds = originalList;
    clearClaudeMythosModelCache();
  });

  test('adds the Mythos row after the plan rows for a credential that lists Mythos', async () => {
    claudeMythosModelSource.listModelIds = async () => ['claude-mythos-5-2'];
    const file: AuthFileItem = {
      name: 'claude-mythos.json',
      type: 'claude',
      authIndex: 'm1',
      ...fileWith({ 'claude-mythos-5-2': ['2026-12-02T17:17:16Z', mythosRejected] }),
    };
    const data = await CLAUDE_CONFIG.fetchQuota(file, t);
    expect(data.windows.map((window) => window.id)).toEqual([
      'seven-day',
      'seven-day-fable',
      CLAUDE_MYTHOS_WINDOW_ID,
    ]);
  });

  test('adds no row for a credential without Mythos, and survives an unreadable model list', async () => {
    claudeMythosModelSource.listModelIds = async () => ['claude-opus-5-5'];
    const plain = await CLAUDE_CONFIG.fetchQuota(
      { name: 'claude-plain.json', type: 'claude', authIndex: 'p1' },
      t
    );
    expect(plain.windows.map((window) => window.id)).toEqual(['seven-day', 'seven-day-fable']);

    claudeMythosModelSource.listModelIds = async () => {
      throw new Error('offline');
    };
    const unknown = await CLAUDE_CONFIG.fetchQuota(
      { name: 'claude-unknown.json', type: 'claude', authIndex: 'u1' },
      t
    );
    expect(unknown.windows.map((window) => window.id)).toEqual(['seven-day', 'seven-day-fable']);
  });
});

describe('Claude Mythos row rendering', () => {
  const translations = i18n.cloneInstance({ lng: 'en' });
  const classes = bindQuotaClasses(
    Object.fromEntries(QUOTA_CLASS_KEYS.map((key) => [key, key])),
    'claude-mythos-test'
  );
  const render = (state: ClaudeQuotaState) =>
    renderToStaticMarkup(
      createElement(
        I18nextProvider,
        { i18n: translations },
        createElement(ClaudeQuotaBody, { quota: state, classes })
      )
    );

  test('shows the label, the remaining share and where the reading came from', () => {
    const observedAtMs = Date.parse('2026-12-02T17:17:16Z');
    const window = resolveClaudeMythosWindow(
      fileWith({
        'claude-mythos-5-2': [
          '2026-12-02T17:17:16Z',
          {
            'Anthropic-Ratelimit-Unified-7d_oi-Utilization': '0.25',
            'Anthropic-Ratelimit-Unified-7d_oi-Reset': String(weekReset),
          },
        ],
      }),
      true,
      now,
      translations.t
    )!;
    const html = render({ status: 'success', windows: [window] });
    expect(html).toContain('Weekly Mythos limit');
    expect(html).toContain('75%');
    expect(html).toContain(`From reply headers at ${formatInstantShort(observedAtMs)}`);
  });

  test('an unknown row says no reply has been seen', () => {
    const window = resolveClaudeMythosWindow({}, true, now, translations.t)!;
    const html = render({ status: 'success', windows: [window] });
    expect(html).toContain('Weekly Mythos limit');
    expect(html).toContain('--');
    expect(html).toContain('No Mythos reply seen yet');
  });
});
