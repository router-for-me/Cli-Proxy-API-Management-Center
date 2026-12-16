import type { Config } from '@/types';
import type { SponsorProviderDefinition } from './sponsorDefinitions';
import type { SponsorProviderRaw } from './types';

const baseUrl = 'https://api.modelgo.ai';
const v1 = `${baseUrl}/v1`;

export const modelGoDefinition: SponsorProviderDefinition = {
  brand: 'modelGo',
  displayName: 'ModelGo',
  providerName: 'modelgo',
  affiliateUrl:
    'https://modelgo.ai/?utm_source=cliproxyapi&utm_medium=sponsorship&utm_content=app&campaign_id=cliproxyapi&ad_group_id=app',
  protocols: ['openai', 'claude', 'codex'],
  protocolLabels: ['openai', 'anthropic', 'codexResponses'],
  defaultProtocol: 'openai',
  baseUrlOptions: [
    {
      id: 'modelGo',
      baseUrl,
      openaiBaseUrl: v1,
      anthropicBaseUrl: baseUrl,
      codexBaseUrl: v1,
      geminiBaseUrl: '',
    },
  ],
  supportsUsageCheck: false,
  resolveBaseUrl: () => baseUrl,
  getProtocolUrls: () => ({ openai: v1, anthropic: baseUrl, codex: v1, gemini: '' }),
};

const normalize = (url?: string) => url?.trim().toLowerCase().replace(/\/+$/, '');

export const buildModelGoRaw = (config?: Config | null): SponsorProviderRaw => ({
  openai: (config?.openaiCompatibility ?? [])
    .map((item, index) => ({ config: item, index: item.sourceIndex ?? index }))
    .filter((item) => normalize(item.config.baseUrl) === v1),
  claude: (config?.claudeApiKeys ?? [])
    .map((config, index) => ({ config, index }))
    .filter((item) => normalize(item.config.baseUrl) === baseUrl),
  codex: (config?.codexApiKeys ?? [])
    .map((config, index) => ({ config, index }))
    .filter((item) => normalize(item.config.baseUrl) === v1),
  gemini: [],
});
