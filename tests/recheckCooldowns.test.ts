import { afterEach, expect, spyOn, test } from 'bun:test';
import { recheckCooldowns } from '@/features/quota/providers/codex/recheckCooldowns';
import { apiCallApi, authFilesApi } from '@/services/api';
import type { AuthFileItem } from '@/types';
import { CODEX_USAGE_URL } from '@/utils/quota';

const mocks: Array<{ mockRestore(): void }> = [];
afterEach(() => {
  for (const m of mocks.splice(0)) m.mockRestore();
});
function fixture(mode = 'ok') {
  const timer = {
    scope: 'model' as const,
    modelKey: 'sample',
    reason: 'quota',
    remainingSeconds: 65,
    retryAt: '2027-01-01T00:00:00Z',
  };
  const row: AuthFileItem = {
    type: 'codex',
    name: 'demo.json',
    authIndex: 'a',
    chatgpt_account_id: 'example',
    cooldownSnapshot: { records: [timer], receivedAtMs: 0 },
  };
  const done = { ...row, cooldownSnapshot: { records: [], receivedAtMs: 1 } };
  const calls: string[] = [];
  let valid = true;
  const list = spyOn(authFilesApi, 'list').mockImplementation(async (lookup) => {
    if (!lookup)
      return { files: [{ ...row, type: 'claude' }, { ...row, disabled: true }, done, row, row] };
    if (mode === 'changed') return { files: [{ ...row, name: 'other.json' }] };
    return { files: [calls.includes('reset') && mode !== 'unchanged' ? done : row] };
  });
  const request = spyOn(apiCallApi, 'request').mockImplementation(async (payload) => {
    if (payload.url === CODEX_USAGE_URL) {
      calls.push('usage');
      return {
        body: {
          rate_limit: {
            allowed: true,
            limit_reached: false,
            primary_window: { used_percent: 2 },
            secondary_window: { used_percent: mode === 'weekly' ? 100 : 15 },
          },
        },
        statusCode: mode === 'expired' ? 401 : 200,
        header: {},
        bodyText: '',
      };
    }
    calls.push(payload.url.endsWith('/codex/responses') ? 'probe' : 'unexpected');
    if (mode === 'session') valid = false;
    const event = {
      type: 'response.completed',
      response: {
        status: 'completed',
        model: 'sample',
        output: [{ type: 'message', content: [{ type: 'output_text', text: 'OK' }] }],
      },
    };
    return {
      statusCode: mode === 'limited' ? 429 : 200,
      body: null,
      header: {},
      bodyText: mode === 'incomplete' ? '' : 'data: ' + JSON.stringify(event),
    };
  });
  const reset = spyOn(authFilesApi, 'resetCooldown').mockImplementation(async (authIndex) => {
    calls.push('reset');
    return { status: 'ok', auth_index: mode === 'mismatch' ? 'b' : authIndex, models: ['sample'] };
  });
  mocks.push(list, request, reset);
  return { row, timer, calls, run: () => recheckCooldowns(() => valid) };
}
test('rechecks the entire list, verifies the specific model and confirms the reset by reading back', async () => {
  const { calls, run } = fixture();
  expect(await run()).toEqual({ updated: 1, kept: 0, failed: 0 });
  expect(calls).toEqual(['usage', 'probe', 'reset']);
});
test.each(['expired', 'weekly', 'limited', 'incomplete', 'changed', 'session'])(
  'preserves cooldown on %s',
  async (mode) => {
    const { calls, run } = fixture(mode);
    expect((await run()).updated).toBe(0);
    expect(calls).not.toContain('reset');
    if (mode === 'expired' || mode === 'weekly') expect(calls).toEqual(['usage']);
  }
);
test.each(['unchanged', 'mismatch'])('does not claim success for %s', async (mode) => {
  const { run } = fixture(mode);
  expect((await run()).failed).toBe(1);
});
test('skips mixed restrictions without probing', async () => {
  const { row, timer, calls, run } = fixture();
  row.cooldownSnapshot?.records?.push({ ...timer, reason: 'unauthorized' });
  await run();
  expect(calls).toEqual([]);
});
test('checks each underlying model once and preserves the entire credential if a probe fails', async () => {
  const { row, timer, calls, run } = fixture();
  row.cooldownSnapshot?.records?.push(
    { ...timer, modelKey: 'inherited', reason: 'credential_quota' },
    { ...timer, modelKey: 'other' }
  );
  await run();
  expect(calls).toEqual(['usage', 'probe', 'probe']);
});
