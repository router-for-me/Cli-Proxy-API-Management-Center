import { afterEach, describe, expect, spyOn, test } from 'bun:test';
import type { TFunction } from 'i18next';
import { CODEX_CONFIG } from '@/features/quota/providers/codex/data';
import { apiCallApi, authFilesApi, apiClient } from '@/services/api';
import {
  CODEX_RATE_LIMIT_RESET_CREDITS_CONSUME_URL,
  CODEX_RATE_LIMIT_RESET_CREDITS_URL,
  CODEX_USAGE_URL,
} from '@/utils/quota';

const t = ((key: string) => key) as TFunction;
const file = { name: 'codex-test.json', auth_index: 'test-index', type: 'codex' };
const response = (body: unknown, statusCode = 200) => ({
  statusCode,
  body,
  bodyText: JSON.stringify(body),
  header: {},
});
const reset = () => CODEX_CONFIG.resetQuota!(file, t);
const mocks: Array<{ mockRestore(): void }> = [];
afterEach(() => {
  for (const mock of mocks.splice(0)) mock.mockRestore();
});

function setup(body: unknown, statusCode = 200) {
  const calls: string[] = [];
  const request = spyOn(apiCallApi, 'request').mockImplementation(async (payload) => {
    if (payload.url === CODEX_RATE_LIMIT_RESET_CREDITS_CONSUME_URL) {
      calls.push('consume');
      return response(body, statusCode);
    }
    if (payload.url === CODEX_RATE_LIMIT_RESET_CREDITS_URL) {
      calls.push('credits-read');
      return response({ available_count: 0, credits: [] });
    }
    calls.push('read');
    return response({ credits: [] });
  });
  const clear = spyOn(authFilesApi, 'resetCooldown').mockImplementation(async () => {
    calls.push('clear');
    return { status: 'ok', auth_index: 'test-index', models: [] };
  });
  mocks.push(request, clear);
  return { calls, request, clear };
}

async function expectReadOnly(message: string) {
  const state = await reset();
  expect(state.status).toBe('error');
  expect(state.error).toBe(message);
  expect(CODEX_CONFIG.canResetQuota!(state)).toBeFalse();
}

describe('Codex reset gateway cooldown', () => {
  test.each(['reset', 'already_redeemed'])(
    'clears only after confirmed %s, before reads',
    async (code) => {
      const { calls, clear } = setup({ code, windows_reset: 0 });
      expect((await reset()).status).toBe('success');
      expect(calls.slice(0, 4)).toEqual(['credits-read', 'consume', 'clear', 'read']);
      expect(clear).toHaveBeenCalledTimes(1);
      expect(clear).toHaveBeenCalledWith('test-index');
    }
  );

  test.each(['no_credit', 'nothing_to_reset', 'unknown'])('does not clear for %s', async (code) => {
    const { calls } = setup({ code });
    await expect(reset()).rejects.toThrow('codex_quota.reset_not_confirmed');
    expect(calls).toEqual(['credits-read', 'consume']);
  });

  test('does not clear on HTTP failure', async () => {
    const { calls } = setup({ code: 'reset' }, 503);
    await expect(reset()).rejects.toThrow();
    expect(calls).toEqual(['credits-read', 'consume']);
  });

  test('does not clear on transport failure', async () => {
    const { request, clear } = setup({});
    request.mockRejectedValue(new Error('timeout'));
    await expect(reset()).rejects.toThrow('timeout');
    expect(clear).not.toHaveBeenCalled();
  });

  test('directs cooldown failures to manual clearing, without another consume', async () => {
    const { request, clear } = setup({ code: 'reset' });
    clear.mockRejectedValue(new Error('offline'));
    await expectReadOnly('codex_quota.reset_cooldown_failed');
    expect(request).toHaveBeenCalledTimes(2);
  });

  test.each(['usage', 'credits'])(
    'requires a reread when %s GET fails after redemption',
    async (failed) => {
      const { request } = setup({});
      request.mockImplementation(async ({ method, url }) => {
        if (method === 'POST') return response({ code: 'already_redeemed' });
        if ((url === CODEX_USAGE_URL) === (failed === 'usage')) return response({}, 503);
        return response({ rate_limit_reset_credits: { available_count: 2 } });
      });
      await expectReadOnly('codex_quota.reset_refresh_failed');
      expect(request.mock.calls.filter(([payload]) => payload.method === 'POST')).toHaveLength(1);
    }
  );

  test('rejects mismatched cooldown acknowledgements', async () => {
    const { clear } = setup({ code: 'reset' });
    clear.mockResolvedValue({ status: 'ok', auth_index: 'other-index', models: [] });
    await expectReadOnly('codex_quota.reset_cooldown_failed');
  });

  test('does not clear after connection changes during redemption', async () => {
    const { clear } = setup({ code: 'reset' });
    const revision = spyOn(apiClient, 'getConnectionRevision')
      .mockReturnValueOnce(1)
      .mockReturnValue(2);
    mocks.push(revision);
    await expectReadOnly('codex_quota.reset_cooldown_failed');
    expect(clear).not.toHaveBeenCalled();
  });

  test('pins the earliest-expiring available reset credit in the consume body', async () => {
    const consumeBodies: string[] = [];
    const request = spyOn(apiCallApi, 'request').mockImplementation(async (payload) => {
      if (payload.url === CODEX_RATE_LIMIT_RESET_CREDITS_URL) {
        return response({
          available_count: 3,
          credits: [
            {
              id: 'later-credit',
              reset_type: 'codex_rate_limits',
              status: 'available',
              granted_at: '2026-11-26T06:29:04Z',
              expires_at: '2026-12-26T06:29:04Z',
            },
            {
              id: 'soonest-credit',
              reset_type: 'codex_rate_limits',
              status: 'available',
              granted_at: '2026-11-24T16:50:27Z',
              expires_at: '2026-12-02T16:50:18Z',
            },
            {
              id: 'redeemed-credit',
              reset_type: 'codex_rate_limits',
              status: 'redeemed',
              granted_at: '2026-11-01T00:00:00Z',
              expires_at: '2026-12-01T00:00:00Z',
            },
          ],
        });
      }
      if (payload.url === CODEX_RATE_LIMIT_RESET_CREDITS_CONSUME_URL) {
        consumeBodies.push(payload.data ?? '');
        return response({ code: 'reset' });
      }
      return response({ credits: [] });
    });
    const clear = spyOn(authFilesApi, 'resetCooldown').mockResolvedValue({
      status: 'ok',
      auth_index: 'test-index',
      models: [],
    });
    mocks.push(request, clear);

    expect((await reset()).status).toBe('success');
    expect(consumeBodies).toHaveLength(1);
    expect(JSON.parse(consumeBodies[0]).credit_id).toBe('soonest-credit');
  });

  test('omits credit_id when the credit list cannot be read', async () => {
    const consumeBodies: string[] = [];
    let creditListReads = 0;
    const request = spyOn(apiCallApi, 'request').mockImplementation(async (payload) => {
      if (payload.url === CODEX_RATE_LIMIT_RESET_CREDITS_URL) {
        creditListReads += 1;
        if (creditListReads === 1) return response({ error: 'unavailable' }, 503);
        return response({ available_count: 0, credits: [] });
      }
      if (payload.url === CODEX_RATE_LIMIT_RESET_CREDITS_CONSUME_URL) {
        consumeBodies.push(payload.data ?? '');
        return response({ code: 'reset' });
      }
      return response({ credits: [] });
    });
    const clear = spyOn(authFilesApi, 'resetCooldown').mockResolvedValue({
      status: 'ok',
      auth_index: 'test-index',
      models: [],
    });
    mocks.push(request, clear);

    expect((await reset()).status).toBe('success');
    expect(consumeBodies).toHaveLength(1);
    expect(JSON.parse(consumeBodies[0]).credit_id).toBeUndefined();
  });
});
