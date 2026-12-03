import { describe, expect, test } from 'bun:test';
import { parseDocument } from 'yaml';
import { ADDITION_FIELDS } from '@/features/config/visualConfigAdditions';
import { SERVER_FIELDS } from '@/features/config/visualConfigServer';
import { readConfigBoolean } from '@/features/config/visualConfigBoolean';
import { readCommercialModeFromYaml } from '@/features/config/hooks/useConfigDocument';
import { DEFAULT_VISUAL_VALUES, type VisualConfigValues } from '@/types/visualConfig';
import { runVisualConfig } from './helpers/visualConfig';

const trueSpellings = ['y', 'Y', 'yes', 'Yes', 'YES', 'on', 'On', 'ON'];
const falseSpellings = ['n', 'N', 'no', 'No', 'NO', 'off', 'Off', 'OFF'];
const coreBooleanFields: { key: keyof VisualConfigValues; path: string[] }[] = [
  { key: 'tlsEnable', path: ['server', 'tls', 'enable'] },
  { key: 'rmAllowRemote', path: ['management', 'allow-remote'] },
  { key: 'rmDisableControlPanel', path: ['management', 'disable-control-panel'] },
  { key: 'rmDisableAutoUpdatePanel', path: ['management', 'disable-auto-update-panel'] },
  { key: 'pluginsEnabled', path: ['plugins', 'enabled'] },
  { key: 'debug', path: ['observability', 'logs', 'debug'] },
  { key: 'commercialMode', path: ['server', 'commercial-mode'] },
  { key: 'loggingToFile', path: ['observability', 'logs', 'logging-to-file'] },
  { key: 'usageStatisticsEnabled', path: ['observability', 'usage', 'usage-statistics-enabled'] },
  { key: 'forceModelPrefix', path: ['routing', 'force-model-prefix'] },
  { key: 'passthroughHeaders', path: ['requests', 'passthrough-headers'] },
  { key: 'disableCooling', path: ['routing', 'cooldown', 'disable-cooling'] },
  { key: 'wsAuth', path: ['oauth', 'providers', 'aistudio', 'ws-auth'] },
  {
    key: 'antigravitySignatureCacheEnabled',
    path: ['oauth', 'providers', 'antigravity', 'signature-cache-enabled'],
  },
  {
    key: 'antigravitySignatureBypassStrict',
    path: ['oauth', 'providers', 'antigravity', 'signature-bypass-strict'],
  },
  {
    key: 'claudeHeaderStabilizeDeviceProfile',
    path: ['upstream', 'claude', 'header-defaults', 'stabilize-device-profile'],
  },
  {
    key: 'quotaAntigravityCredits',
    path: ['oauth', 'providers', 'antigravity', 'antigravity-credits'],
  },
  { key: 'routingSessionAffinity', path: ['routing', 'session-affinity'] },
];
const booleanFields = [
  ...[...ADDITION_FIELDS, ...SERVER_FIELDS].filter((field) => field.kind === 'boolean'),
  ...coreBooleanFields,
];

describe('backend-compatible visual booleans', () => {
  test('matches yaml.v3 bool spellings without interpreting arbitrary strings or numbers', () => {
    for (const fallback of [false, true]) {
      expect(readConfigBoolean(true, fallback)).toBe(true);
      expect(readConfigBoolean(false, fallback)).toBe(false);
      for (const value of trueSpellings) expect(readConfigBoolean(value, fallback)).toBe(true);
      for (const value of falseSpellings) expect(readConfigBoolean(value, fallback)).toBe(false);
      // Quoted true/false and unconventional casing/whitespace are not bool strings in yaml.v3.
      for (const value of [null, undefined, '', 'true', 'false', 'yEs', 'oFF', ' yes ', 0, 1, {}]) {
        expect(readConfigBoolean(value, fallback)).toBe(fallback);
      }
    }
  });

  test('commercial-mode restart warning reads backend bool spellings', () => {
    for (const value of trueSpellings) {
      expect(readCommercialModeFromYaml(`server:\n  commercial-mode: ${value}\n`)).toBe(true);
    }
    for (const value of falseSpellings) {
      expect(readCommercialModeFromYaml(`server:\n  commercial-mode: ${value}\n`)).toBe(false);
    }
    expect(readCommercialModeFromYaml('server:\n  commercial-mode: "true"\n')).toBe(false);
  });

  for (const { key, path } of booleanFields) {
    test(`${key}: loads backend booleans, preserves untouched YAML, and saves the opposite value`, () => {
      for (const [spellings, enabled] of [
        [trueSpellings, true],
        [falseSpellings, false],
      ] as const) {
        for (const spelling of spellings) {
          for (const quoted of [false, true]) {
            const doc = parseDocument('future: retained # keep\n');
            doc.setIn(path, 'BOOL_FIXTURE');
            const yaml = doc
              .toString()
              .replace('BOOL_FIXTURE', quoted ? `"${spelling}"` : spelling);
            const loaded = runVisualConfig(yaml);
            expect(loaded.visualValues[key]).toBe(enabled);
            expect(loaded.visualDirty).toBe(false);
            expect(loaded.applyVisualChangesToYaml(yaml)).toBe(yaml);

            const changed = runVisualConfig(yaml, [{ [key]: !enabled }]);
            expect([...changed.visualDirtyFields]).toEqual([key]);
            const output = changed.applyVisualChangesToYaml(yaml);
            expect(parseDocument(output).getIn(path)).toBe(!enabled);
            expect(runVisualConfig(output).visualValues[key]).toBe(!enabled);
            expect(output).toContain('future: retained # keep');

            const same = runVisualConfig(yaml, [{ [key]: enabled }]);
            expect(same.visualDirty).toBe(false);
          }
        }
      }
    });

    test(`${key}: absent and null still use the declared default`, () => {
      expect(runVisualConfig('{}').visualValues[key]).toBe(DEFAULT_VISUAL_VALUES[key]);
      const doc = parseDocument('{}');
      doc.setIn(path, null);
      expect(runVisualConfig(doc.toString()).visualValues[key]).toBe(DEFAULT_VISUAL_VALUES[key]);
    });
  }
});
