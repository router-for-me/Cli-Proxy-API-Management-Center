import { afterEach, describe, expect, test } from 'bun:test';
import { apiClient } from '../src/services/api/client';
import { providersApi } from '../src/services/api/providers';
import {
  normalizeGeminiKeyConfig,
  normalizeOpenAIProvider,
  normalizeProviderKeyConfig,
} from '../src/services/api/transformers';

import { mockConditionalProviderWrites } from './helpers/conditionalProviderWrites';

mockConditionalProviderWrites();

const originalGet = apiClient.get;
const originalPut = apiClient.put;

afterEach(() => {
  apiClient.get = originalGet;
  apiClient.put = originalPut;
});

describe('provider credential weight normalization', () => {
  test('reads weight for direct API key credentials', () => {
    expect(normalizeGeminiKeyConfig({ 'api-key': 'gemini-key', weight: 5 })?.weight).toBe(5);
    expect(normalizeProviderKeyConfig({ 'api-key': 'provider-key', weight: 0 })?.weight).toBe(0);
  });

  test('reads per-key weight for OpenAI-compatible providers', () => {
    const provider = normalizeOpenAIProvider({
      name: 'example',
      'base-url': 'https://example.com/v1',
      keys: [{ 'api-key': 'key-a', weight: 3 }, { 'api-key': 'key-b' }],
    });

    expect(provider?.apiKeyEntries[0]?.weight).toBe(3);
    expect(provider?.apiKeyEntries[1]?.weight).toBeUndefined();
  });

  test('reads the OpenAI-compatible insecure TLS flag only when boolean', () => {
    const base = { name: 'example', 'base-url': 'https://example.com/v1' };
    expect(normalizeOpenAIProvider({ ...base, insecure: true })?.insecure).toBe(true);
    expect(normalizeOpenAIProvider({ ...base, insecure: false })?.insecure).toBe(false);
    expect(normalizeOpenAIProvider(base)).not.toHaveProperty('insecure');
    expect(normalizeOpenAIProvider({ ...base, insecure: 'true' })).not.toHaveProperty('insecure');
  });

  test('removes a cleared Vertex weight while preserving unknown fields', async () => {
    let written: unknown;
    apiClient.get = (async () => ({
      'api-keys': {
        vertex: [
          {
            name: 'vertex-1',
            'base-url': 'https://vertex.example',
            keys: [{ 'api-key': 'vertex-key', weight: 9, 'future-field': 'keep' }],
          },
        ],
      },
    })) as typeof apiClient.get;
    apiClient.put = (async (_url: string, data?: unknown) => {
      written = data;
      return undefined;
    }) as typeof apiClient.put;

    await providersApi.updateVertexConfig('vertex-key', 'https://vertex.example', {
      apiKey: 'vertex-key',
      baseUrl: 'https://vertex.example',
      weight: undefined,
    });

    expect(written).toEqual([
      {
        name: 'vertex-1',
        'base-url': 'https://vertex.example',
        keys: [{ 'api-key': 'vertex-key', 'future-field': 'keep' }],
      },
    ]);
  });

  test('writes and clears nested OpenAI-compatible key weights', async () => {
    let written: unknown;
    apiClient.get = (async () => ({
      'api-keys': {
        'openai-compatibility': [
          {
            name: 'example',
            'base-url': 'https://example.com/v1',
            keys: [
              { 'api-key': 'key-a', weight: 8, custom: 'keep-a' },
              { 'api-key': 'key-b', custom: 'keep-b' },
            ],
          },
        ],
      },
    })) as typeof apiClient.get;
    apiClient.put = (async (_url: string, data?: unknown) => {
      written = data;
      return undefined;
    }) as typeof apiClient.put;

    const current = (await providersApi.getOpenAIProviders())[0];
    await providersApi.updateOpenAIProvider('example', 0, {
      ...current,
      apiKeyEntries: [
        { ...current.apiKeyEntries[0], weight: undefined },
        { ...current.apiKeyEntries[1], weight: 4 },
      ],
    });

    expect(written).toEqual([
      {
        name: 'example',
        'base-url': 'https://example.com/v1',
        keys: [
          { 'api-key': 'key-a', custom: 'keep-a' },
          { 'api-key': 'key-b', custom: 'keep-b', weight: 4 },
        ],
      },
    ]);
  });
});
