import { afterEach, expect, test } from 'bun:test';
import { buildProviderKeyConfig } from '@/features/providers/useProviderWorkbench';
import type { ProviderEntryFormInput } from '@/features/providers/types';
import { apiClient } from '@/services/api/client';
import { providersApi } from '@/services/api/providers';
import { normalizeProviderGroups } from '@/services/api/transformers';
import type { ProviderKeyConfig } from '@/types';
import { mockConditionalProviderWrites } from './helpers/conditionalProviderWrites';

mockConditionalProviderWrites();

const originalGet = apiClient.get;
const originalPut = apiClient.put;
afterEach(() => {
  apiClient.get = originalGet;
  apiClient.put = originalPut;
});

function claudeBackend(group: Record<string, unknown>) {
  let state = [structuredClone(group)];
  apiClient.get = (async () => ({
    'api-keys': { claude: structuredClone(state) },
  })) as typeof apiClient.get;
  apiClient.put = (async (_url: string, data: unknown) => {
    state = structuredClone(data as Record<string, unknown>[]);
  }) as typeof apiClient.put;
  return () => state[0];
}

const row = (group: Record<string, unknown>) =>
  (normalizeProviderGroups([group]) as ProviderKeyConfig[])[0];
const firstKey = (group: Record<string, unknown>) => (group.keys as Record<string, unknown>[])[0];

const input: ProviderEntryFormInput = {
  apiKey: '',
  name: '',
  baseUrl: '',
  prefix: '',
  proxyUrl: '',
  disabled: false,
  models: [],
  headers: [],
  excludedModelsText: '',
  cloak: { mode: '', strictMode: false, sensitiveWordsText: '', cacheUserId: false },
};

test('an unchecked cache-user-id is only an override when the key already has one', () => {
  const plain = buildProviderKeyConfig('claude', input) as ProviderKeyConfig;
  expect(plain.cloak?.cacheUserId).toBeUndefined();
  const existing = row({ keys: [{ 'api-key': 'fixture', cloak: { 'cache-user-id': true } }] });
  const cleared = buildProviderKeyConfig('claude', input, existing) as ProviderKeyConfig;
  expect(cleared.cloak?.cacheUserId).toBe(false);
});

test('Claude keeps opaque cloak fields when the last editable setting is cleared or added back', async () => {
  const opaque = { entrypoint: 'sdk-cli', 'system-prompt-prefix': 'fixture' };
  const group = claudeBackend({
    name: 'fixture',
    keys: [{ 'api-key': 'fixture-key', cloak: { ...opaque, mode: 'auto' } }],
  });
  const edit = async (cloak?: ProviderKeyConfig['cloak']) => {
    const config = row(group());
    await providersApi.updateClaudeConfig(config.apiKey, undefined, { ...config, cloak });
  };
  await edit();
  expect(firstKey(group()).cloak).toEqual(opaque);
  await edit({ cacheUserId: true });
  await edit({ cacheUserId: false });
  expect(firstKey(group()).cloak).toEqual({ ...opaque, 'cache-user-id': false });
});
