import { expect, test } from 'bun:test';
import { buildOpenAIConfig } from '@/features/providers/useProviderWorkbench';
import type { ProviderEntryFormInput } from '@/features/providers/types';

const input: ProviderEntryFormInput = {
  apiKey: '',
  name: 'fixture',
  baseUrl: 'https://example.invalid',
  prefix: '',
  proxyUrl: '',
  disabled: false,
  models: [],
  headers: [],
  excludedModelsText: '',
};

test('blank OpenAI rows do not restore removed credentials at the same position', () => {
  const existing = {
    name: 'fixture',
    baseUrl: 'https://example.invalid',
    apiKeyEntries: ['fixture-a', 'fixture-b'].map((apiKey) => ({ apiKey })),
  };
  const config = buildOpenAIConfig(
    {
      ...input,
      apiKeyEntries: [
        { apiKey: '', existingApiKey: 'fixture-a', sourceIndex: 0, proxyUrl: '' },
        { apiKey: ' ', proxyUrl: '' },
      ],
    },
    existing
  );
  expect(config.apiKeyEntries).toEqual([{ apiKey: 'fixture-a', sourceIndex: 0 }]);
});
