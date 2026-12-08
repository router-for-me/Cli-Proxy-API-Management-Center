import { describe, expect, test } from 'bun:test';
import {
  BUCKET_MS,
  buildAccountRows,
  buildTraffic,
  signalReadings,
} from '@/features/dashboard/prox/model';
import type { QuotaHistory } from '@/services/api/quotaHistory';
import type { AuthFileItem } from '@/types/authFile';

const H = 60 * 60 * 1000;
const NOW = Date.UTC(2026, 9, 27, 17, 47, 12);
const sec = (ms: number) => String(Math.floor(ms / 1000));
const bucket = (success: number, failed = 0) => ({ success, failed });

const claudeQuota = (fiveUsed: number, weekUsed: number, weekReset: number, observed = NOW) => ({
  observed_at: new Date(observed).toISOString(),
  signals: {
    'Anthropic-Ratelimit-Unified-5h-Utilization': String(fiveUsed),
    'Anthropic-Ratelimit-Unified-5h-Reset': sec(NOW + 2 * H),
    'Anthropic-Ratelimit-Unified-7d-Utilization': String(weekUsed),
    'Anthropic-Ratelimit-Unified-7d-Reset': sec(weekReset),
  },
});

const file = (name: string, extra: Partial<AuthFileItem> = {}): AuthFileItem => ({
  name,
  type: 'claude',
  email: `${name}@example.com`,
  ...extra,
});

describe('traffic', () => {
  test('aligns sources on the newest bucket and stamps epoch-aligned starts', () => {
    const traffic = buildTraffic(
      [
        { provider: 'claude', buckets: [bucket(1), bucket(2), bucket(3, 1)] },
        { provider: 'codex', buckets: [bucket(5)] },
      ],
      NOW
    );
    const lastStart = Math.floor(NOW / BUCKET_MS) * BUCKET_MS;
    expect(traffic.points.map((point) => point.start)).toEqual([
      lastStart - 2 * BUCKET_MS,
      lastStart - BUCKET_MS,
      lastStart,
    ]);
    expect(traffic.points[2]).toMatchObject({
      success: 8,
      failed: 1,
      total: 9,
      byProvider: { claude: 4, codex: 5 },
    });
    expect(traffic.total).toBe(12);
    expect(traffic.providers).toEqual(['claude', 'codex']);
    expect(traffic.successRate).toBeCloseTo((11 / 12) * 100);
  });

  test('has no rate and no providers without requests', () => {
    const traffic = buildTraffic([{ provider: 'claude', buckets: [bucket(0), bucket(0)] }], NOW);
    expect(traffic.points).toHaveLength(2);
    expect(traffic.successRate).toBeNull();
    expect(traffic.providers).toEqual([]);
  });
});

describe('quota headers', () => {
  test('reads Claude utilization fractions as percentages', () => {
    const { fiveHour, weekly } = signalReadings('claude', claudeQuota(0.36, 0.48, NOW + 30 * H));
    expect(fiveHour?.used).toBeCloseTo(36);
    expect(weekly?.used).toBeCloseTo(48);
    expect(weekly?.resetAt).toBe(Number(sec(NOW + 30 * H)) * 1000);
  });

  test('maps Codex windows by length, not by slot', () => {
    const { fiveHour, weekly } = signalReadings('codex', {
      observed_at: new Date(NOW).toISOString(),
      signals: {
        'X-Codex-Primary-Window-Minutes': '10080',
        'X-Codex-Primary-Used-Percent': '19',
        'X-Codex-Primary-Reset-At': sec(NOW + 100 * H),
        'X-Codex-Secondary-Window-Minutes': '0',
        'X-Codex-Secondary-Used-Percent': '0',
      },
    });
    expect(fiveHour).toBeNull();
    expect(weekly).toMatchObject({ used: 19, resetAt: Number(sec(NOW + 100 * H)) * 1000 });
  });

  test('ignores the image-generation limit Codex reports after an image request', () => {
    const readings = signalReadings('codex', {
      observed_at: new Date(NOW).toISOString(),
      signals: {
        'X-Codex-Active-Limit': 'imagegen_premium',
        'X-Codex-Primary-Window-Minutes': '10080',
        'X-Codex-Primary-Used-Percent': '0',
        'X-Codex-Primary-Reset-At': sec(NOW + 20 * H),
      },
    });
    expect(readings).toEqual({ fiveHour: null, weekly: null });
  });
});

describe('account rows', () => {
  test('flags priority only for the serving account with the earliest deadline', () => {
    const rows = buildAccountRows(
      [
        file('soon', { quota: claudeQuota(0.1, 0.5, NOW + 20 * H) }),
        file('later', { quota: claudeQuota(0.1, 0.5, NOW + 60 * H) }),
        file('benched', {
          quota: claudeQuota(0.8, 1, NOW + 7 * H),
          cooldownSnapshot: {
            receivedAtMs: NOW,
            records: [
              { scope: 'credential', reason: 'quota', retryAt: '', remainingSeconds: 7 * 3600 },
            ],
          },
        }),
      ],
      null,
      'weekly-reset-weighted-round-robin',
      NOW
    );
    expect(rows.map((row) => [row.name, row.status, row.priority])).toEqual([
      ['benched@example.com', 'cooling', false],
      ['soon@example.com', 'serving', true],
      ['later@example.com', 'serving', false],
    ]);
    expect(rows[0].statusUntil).toBe(NOW + 7 * H);
  });

  test('flags only the most urgent account of each provider', () => {
    const exempt = (weekReset: number) => ({
      observed_at: new Date(NOW).toISOString(),
      signals: {
        'Anthropic-Ratelimit-Unified-7d-Utilization': '0.2',
        'Anthropic-Ratelimit-Unified-7d-Reset': sec(weekReset),
      },
    });
    const rows = buildAccountRows(
      [
        file('in-35h', { quota: claudeQuota(0.1, 0.5, NOW + 35 * H) }),
        file('in-12h', { quota: exempt(NOW + 12 * H) }),
        file('limited-12h30', { quota: claudeQuota(0.1, 0.5, NOW + 12.5 * H) }),
        file('codex', {
          type: 'codex',
          quota: {
            observed_at: new Date(NOW).toISOString(),
            signals: {
              'X-Codex-Primary-Window-Minutes': '10080',
              'X-Codex-Primary-Used-Percent': '10',
              'X-Codex-Primary-Reset-At': sec(NOW + 30 * H),
            },
          },
        }),
      ],
      null,
      'weekly-reset-weighted-round-robin',
      NOW
    );
    const flagged = rows.filter((row) => row.priority).map((row) => row.name);
    // Within an hour of the earliest deadline session-limited accounts go first, so
    // 'limited-12h30' beats exempt 'in-12h'.
    expect(flagged).toEqual(['limited-12h30@example.com', 'codex@example.com']);
  });

  test('never flags priority under another routing strategy', () => {
    const rows = buildAccountRows(
      [file('soon', { quota: claudeQuota(0.1, 0.5, NOW + 20 * H) })],
      null,
      'round-robin',
      NOW
    );
    expect(rows[0].priority).toBe(false);
  });

  test('prefers the newer of the quota headers and the recorded history', () => {
    const history: QuotaHistory = {
      enabled: true,
      now: NOW,
      pollIntervalSeconds: 600,
      accounts: [
        {
          authId: 'a',
          authIndex: 'idx-1',
          fileName: 'a',
          provider: 'claude',
          label: '',
          email: '',
          plan: '',
          windows: [
            {
              id: 'seven_day',
              periodSeconds: 7 * 24 * 3600,
              points: [{ t: NOW - 5 * 60 * 1000, used: 70, resetAt: NOW + 50 * H }],
              droppedAt: null,
            },
          ],
        },
      ],
    };
    const rows = buildAccountRows(
      [file('a', { authIndex: 'idx-1', quota: claudeQuota(0.1, 0.4, NOW + 50 * H, NOW - H) })],
      history,
      'round-robin',
      NOW
    );
    expect(rows[0].weekly?.used).toBe(70);
    expect(rows[0].fiveHour?.used).toBeCloseTo(10);
  });

  test('ignores a recorded window the credential no longer reports', () => {
    const history: QuotaHistory = {
      enabled: true,
      now: NOW,
      pollIntervalSeconds: 600,
      accounts: [
        {
          authId: 'a',
          authIndex: 'idx-1',
          fileName: 'a',
          provider: 'claude',
          label: '',
          email: '',
          plan: 'max20',
          windows: [
            {
              id: 'five_hour',
              periodSeconds: 5 * 3600,
              points: [{ t: NOW - 6 * 24 * H, used: 40, resetAt: NOW + H }],
              droppedAt: NOW - 5 * 60 * 1000,
            },
          ],
        },
      ],
    };
    const rows = buildAccountRows([file('a', { authIndex: 'idx-1' })], history, '', NOW);
    expect(rows[0].fiveHour).toBeNull();
  });

  test('treats a passed reset as an empty window', () => {
    const rows = buildAccountRows(
      [file('a', { quota: claudeQuota(0.9, 1, NOW - H, NOW - 3 * H) })],
      null,
      'weekly-reset-weighted-round-robin',
      NOW
    );
    expect(rows[0].weekly?.used).toBe(0);
    expect(rows[0].weekly?.resetAt).toBe(Number(sec(NOW - H)) * 1000 + 7 * 24 * H);
    // Its next window ends a week after the passed reset, and as the only account it is
    // still first in line.
    expect(rows[0].priority).toBe(true);
  });

  test("ranks by the backend's routing deadline when the history reports one", () => {
    const routed = (authId: string, deadline: number, sessionLimited: boolean) => ({
      authId,
      authIndex: authId,
      fileName: authId,
      provider: 'claude',
      label: '',
      email: '',
      plan: 'max20',
      windows: [],
      routing: { deadline, sessionLimited, sessionShare: 28, drain: 10 },
    });
    const history: QuotaHistory = {
      enabled: true,
      now: NOW,
      pollIntervalSeconds: 600,
      // 'later' resets 2 hours after 'sooner', but its 5-hour windows move it ahead.
      accounts: [routed('sooner', NOW + 20 * H, false), routed('later', NOW + 15.4 * H, true)],
    };
    const rows = buildAccountRows(
      [
        file('sooner', { authIndex: 'sooner', quota: claudeQuota(0, 0, NOW + 20 * H) }),
        file('later', { authIndex: 'later', quota: claudeQuota(0, 0, NOW + 22 * H) }),
      ],
      history,
      'weekly-reset-weighted-round-robin',
      NOW
    );
    expect(rows.filter((row) => row.priority).map((row) => row.name)).toEqual([
      'later@example.com',
    ]);
  });

  test('sums recent requests and reports disabled and unavailable credentials', () => {
    const rows = buildAccountRows(
      [
        file('off', { disabled: true, recentRequests: [bucket(3, 1), bucket(2)] }),
        file('down', { unavailable: true }),
      ],
      null,
      '',
      NOW
    );
    const byName = Object.fromEntries(rows.map((row) => [row.name, row]));
    expect(byName['off@example.com']).toMatchObject({
      status: 'disabled',
      success: 5,
      failed: 1,
      total: 6,
    });
    expect(byName['down@example.com'].status).toBe('unavailable');
  });

  test('marks an exhausted account cooling and keeps priority on the remaining one', () => {
    const history: QuotaHistory = {
      enabled: true,
      now: NOW,
      pollIntervalSeconds: 600,
      accounts: [
        {
          authId: 'ag-empty',
          authIndex: 'ag-empty',
          fileName: 'ag-empty',
          provider: 'antigravity',
          label: '',
          email: '',
          plan: '',
          windows: [
            {
              id: 'five_hour',
              periodSeconds: 5 * 3600,
              points: [{ t: NOW - 5 * 60 * 1000, used: 0, resetAt: NOW + 2 * H }],
              droppedAt: null,
            },
            {
              id: 'seven_day',
              periodSeconds: 7 * 24 * 3600,
              points: [{ t: NOW - 5 * 60 * 1000, used: 100, resetAt: NOW + 110 * H }],
              droppedAt: null,
            },
          ],
        },
        {
          authId: 'ag-ready',
          authIndex: 'ag-ready',
          fileName: 'ag-ready',
          provider: 'antigravity',
          label: '',
          email: '',
          plan: '',
          windows: [
            {
              id: 'five_hour',
              periodSeconds: 5 * 3600,
              points: [{ t: NOW - 5 * 60 * 1000, used: 0, resetAt: NOW + 5 * H }],
              droppedAt: null,
            },
            {
              id: 'seven_day',
              periodSeconds: 7 * 24 * 3600,
              points: [{ t: NOW - 5 * 60 * 1000, used: 1, resetAt: NOW + 157 * H }],
              droppedAt: null,
            },
          ],
        },
      ],
    };
    const rows = buildAccountRows(
      [
        file('ag-empty', { type: 'antigravity', authIndex: 'ag-empty' }),
        file('ag-ready', { type: 'antigravity', authIndex: 'ag-ready' }),
      ],
      history,
      'weekly-reset-weighted-round-robin',
      NOW
    );
    expect(rows.map((row) => [row.name, row.status, row.statusUntil, row.priority])).toEqual([
      ['ag-empty@example.com', 'cooling', NOW + 110 * H, false],
      ['ag-ready@example.com', 'serving', null, true],
    ]);
  });
});
