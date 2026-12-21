import { describe, expect, test } from 'bun:test';
import { openaiToResource } from '../src/features/providers/adapters';
import {
  buildFennoAIRaw,
  FENNO_AI_CODEX_BASE_URL,
  FENNO_AI_PROVIDER_NAME,
} from '../src/features/providers/fennoAI';
import {
  buildQiniuCloudRaw,
  QINIU_CLOUD_BASE_URL_OPTIONS,
  QINIU_CLOUD_PROVIDER_NAME,
} from '../src/features/providers/qiniuCloud';
import {
  APIKEY_FUN_OPENAI_BASE_URL,
  APIKEY_FUN_PROVIDER_NAME,
  buildApiKeyFunRaw,
} from '../src/features/providers/sponsor';
import { buildSponsorBundle } from '../src/features/providers/sponsorBundle';
import { getSponsorProviderDefinition } from '../src/features/providers/sponsorDefinitions';
import { normalizeConfigResponse } from '../src/services/api/transformers';

const openAIConfig = (name: string, baseUrl: string) => ({
  openaiCompatibility: [
    {
      name,
      baseUrl,
      apiKeyEntries: [{ apiKey: 'test-key' }],
    },
  ],
});

const customOpenAIConfig = (name: string) => openAIConfig(name, 'https://gateway.example.com/v1');

const mixedOpenAIConfig = (name: string, officialBaseUrl: string) => ({
  openaiCompatibility: [
    {
      name,
      baseUrl: officialBaseUrl,
      apiKeyEntries: [{ apiKey: 'official-key' }],
    },
    {
      name,
      baseUrl: 'https://gateway.example.com/v1',
      apiKeyEntries: [{ apiKey: 'custom-key' }],
    },
  ],
});

describe('sponsor custom endpoint isolation', () => {
  test('ModelGo resolves the three protocol endpoints and only claims official URLs', () => {
    const definition = getSponsorProviderDefinition('modelGo');
    const root = 'https://api.modelgo.ai';
    expect(definition.protocols).toEqual(['openai', 'claude', 'codex']);
    expect(definition.resolveBaseUrl(null)).toBe(root);
    expect(definition.getProtocolUrls(root)).toEqual({
      openai: `${root}/v1`,
      anthropic: root,
      codex: `${root}/v1`,
      gemini: '',
    });
    const bundle = buildSponsorBundle('modelGo', {
      openaiCompatibility: [
        ...openAIConfig('modelgo', `${root}.example.com/v1`).openaiCompatibility,
        ...openAIConfig('modelgo', `${root}/v1/`).openaiCompatibility,
      ],
      claudeApiKeys: [{ apiKey: 'fixture', baseUrl: root }],
      codexApiKeys: [{ apiKey: 'fixture', baseUrl: `${root}/v1` }],
    });
    expect(bundle.openai.map((item) => item.index)).toEqual([1]);
    expect(bundle.claude).toHaveLength(1);
    expect(bundle.codex).toHaveLength(1);
    expect(bundle.gemini).toEqual([]);
  });

  test('APIKEY.FUN defaults to global acceleration and resolves the mainland endpoint', () => {
    const definition = getSponsorProviderDefinition('apikeyFun');
    expect(definition.resolveBaseUrl(undefined)).toBe('https://ai.api.tm');
    expect(definition.resolveBaseUrl('https://slb.api.tm/v1')).toBe('https://slb.api.tm');
  });

  test('keeps APIKEY.FUN-named custom endpoints in the generic OpenAI group', () => {
    expect(buildApiKeyFunRaw(customOpenAIConfig(APIKEY_FUN_PROVIDER_NAME)).openai).toEqual([]);
  });

  test('keeps Qiniu-named custom endpoints in the generic OpenAI group', () => {
    expect(buildQiniuCloudRaw(customOpenAIConfig(QINIU_CLOUD_PROVIDER_NAME)).openai).toEqual([]);
  });

  test('keeps same-name custom entries outside sponsor delete targets', () => {
    expect(
      buildApiKeyFunRaw(
        mixedOpenAIConfig(APIKEY_FUN_PROVIDER_NAME, APIKEY_FUN_OPENAI_BASE_URL)
      ).openai.map((item) => item.index)
    ).toEqual([0]);
    expect(
      buildQiniuCloudRaw(
        mixedOpenAIConfig(QINIU_CLOUD_PROVIDER_NAME, QINIU_CLOUD_BASE_URL_OPTIONS[0].openaiBaseUrl)
      ).openai.map((item) => item.index)
    ).toEqual([0]);
  });

  test('keeps backend indexes when normalization filters an unnamed item', () => {
    const config = normalizeConfigResponse({
      'api-keys': {
        'openai-compatibility': [
          { 'base-url': 'https://invalid.example.com/v1', keys: [] },
          {
            name: APIKEY_FUN_PROVIDER_NAME,
            'base-url': APIKEY_FUN_OPENAI_BASE_URL,
            keys: [{ 'api-key': 'official-a' }],
          },
          {
            name: APIKEY_FUN_PROVIDER_NAME,
            'base-url': 'https://gateway.example.com/v1',
            keys: [{ 'api-key': 'custom-key' }],
          },
          {
            name: APIKEY_FUN_PROVIDER_NAME,
            'base-url': APIKEY_FUN_OPENAI_BASE_URL,
            keys: [{ 'api-key': 'official-b' }],
          },
        ],
      },
    });

    expect(config.openaiCompatibility?.map((item) => item.sourceIndex)).toEqual([1, 2, 3]);
    expect(buildApiKeyFunRaw(config).openai.map((item) => item.index)).toEqual([1, 3]);
    expect(openaiToResource(config.openaiCompatibility![1], 1).originalIndex).toBe(2);
  });

  test('still aggregates each sponsor official OpenAI endpoint', () => {
    expect(
      buildApiKeyFunRaw(openAIConfig('custom-name', APIKEY_FUN_OPENAI_BASE_URL)).openai.length
    ).toBe(1);
    expect(
      buildQiniuCloudRaw(openAIConfig('custom-name', QINIU_CLOUD_BASE_URL_OPTIONS[0].openaiBaseUrl))
        .openai.length
    ).toBe(1);
  });

  test('FennoAI does not claim OpenAI configs that its form cannot display', () => {
    const raw = buildFennoAIRaw({
      openaiCompatibility: [
        {
          name: FENNO_AI_PROVIDER_NAME,
          baseUrl: FENNO_AI_CODEX_BASE_URL,
          apiKeyEntries: [{ apiKey: 'openai-key' }],
        },
      ],
      codexApiKeys: [{ apiKey: 'codex-key', baseUrl: FENNO_AI_CODEX_BASE_URL }],
    });

    expect(getSponsorProviderDefinition('fennoAI').protocols).toEqual(['codex', 'claude']);
    expect(raw.openai).toEqual([]);
    expect(raw.codex.map((item) => item.index)).toEqual([0]);
  });
});
