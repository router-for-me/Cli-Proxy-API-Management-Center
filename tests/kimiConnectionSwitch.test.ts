import { expect, spyOn, test } from 'bun:test';
import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { kimiToResource } from '@/features/providers/adapters';
import type { ProviderEntryFormInput, SponsorProviderRaw } from '@/features/providers/types';
import { useProviderWorkbench } from '@/features/providers/useProviderWorkbench';
import { apiClient } from '@/services/api/client';
import { providersApi } from '@/services/api/providers';

const raw: SponsorProviderRaw = {
  gemini: [],
  openai: [],
  codex: [{ index: 0, config: { apiKey: 'codex-fixture', baseUrl: 'https://api.moonshot.ai/v1' } }],
  claude: [
    {
      index: 0,
      config: { apiKey: 'claude-fixture', baseUrl: 'https://api.moonshot.ai/anthropic' },
    },
  ],
};

const form: ProviderEntryFormInput = {
  apiKey: 'fixture',
  name: '',
  baseUrl: '',
  prefix: '',
  proxyUrl: '',
  disabled: false,
  models: [],
  headers: [],
  excludedModelsText: '',
};

test.each(['save', 'delete', 'toggle'] as const)(
  'Kimi %s stops before the next protocol when the connection revision changes',
  async (operation) => {
    let workbench!: ReturnType<typeof useProviderWorkbench>;
    function Harness() {
      workbench = useProviderWorkbench();
      return null;
    }
    renderToStaticMarkup(createElement(Harness));
    const resource = kimiToResource(raw)!;
    let revision = 1;
    const session = spyOn(apiClient, 'getConnectionRevision').mockImplementation(() => revision);
    const [first, second] = (
      {
        save: ['createCodexConfig', 'createClaudeConfig'],
        delete: ['deleteCodexConfig', 'deleteClaudeConfig'],
        toggle: ['updateCodexConfig', 'updateClaudeConfig'],
      } as const
    )[operation];
    const firstWrite = spyOn(providersApi, first).mockImplementation(async () => {
      revision++;
    });
    const nextWrite = spyOn(providersApi, second).mockRejectedValue(new Error('unexpected write'));
    try {
      const action =
        operation === 'save'
          ? workbench.createProvider('kimi', {
              ...form,
              sponsorKeyEntries: [
                { ...form, protocol: 'codex' },
                { ...form, protocol: 'claude' },
              ],
            })
          : operation === 'delete'
            ? workbench.deleteProvider(resource)
            : workbench.toggleDisabled(resource, true);
      await expect(action).rejects.toMatchObject({ name: 'AbortError' });
      expect(firstWrite).toHaveBeenCalledTimes(1);
      expect(nextWrite).not.toHaveBeenCalled();
    } finally {
      session.mockRestore();
      firstWrite.mockRestore();
      nextWrite.mockRestore();
    }
  }
);
