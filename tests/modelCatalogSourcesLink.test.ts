import { describe, expect, test } from 'bun:test';
import { readFileSync } from 'node:fs';
import { CONFIG_FIELD_SEARCH_INDEX } from '../src/features/config/searchIndex';

const systemPage = readFileSync(new URL('../src/pages/SystemPage.tsx', import.meta.url), 'utf8');

describe('model catalog sources link', () => {
  test('System page deep-links to a config field that exists', () => {
    const match = systemPage.match(/to="\/config\?field=([A-Za-z]+)"/);
    expect(match?.[1]).toBe('modelCatalog');
    const entry = CONFIG_FIELD_SEARCH_INDEX.find((item) => item.fieldId === match?.[1]);
    expect(entry).toMatchObject({ sectionId: 'advanced', yamlKeys: ['models', 'catalog'] });
  });
});
