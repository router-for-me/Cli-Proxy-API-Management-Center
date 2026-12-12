import { describe, expect, test } from 'bun:test';
import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { I18nextProvider } from 'react-i18next';
import i18n from '@/i18n';
import { DEFAULT_VISUAL_VALUES } from '@/types/visualConfig';
import { SectionConnectivity } from '@/features/config/components/sections/SectionConnectivity';
import { SectionStreaming } from '@/features/config/components/sections/SectionStreaming';
import { SectionAdvanced } from '@/features/config/components/sections/SectionAdvanced';
import { SectionNetwork } from '@/features/config/components/sections/SectionNetwork';
import { SectionOAuthBehavior } from '@/features/config/components/sections/SectionOAuthBehavior';
import { CodexLiveICEServersEditor } from '@/features/config/components/blocks/CodexLiveICEServersEditor';
import { CONFIG_SECTION_IDS } from '@/features/config/constants';
import { CONFIG_FIELD_SEARCH_INDEX, searchConfigFields } from '@/features/config/searchIndex';

const translations = i18n.cloneInstance({ lng: 'en' });
const noop = () => {};
const render = (element: ReturnType<typeof createElement>) =>
  renderToStaticMarkup(createElement(I18nextProvider, { i18n: translations }, element));
const props = { values: DEFAULT_VISUAL_VALUES, disabled: false, onChange: noop };
const escapeText = (value: string) =>
  renderToStaticMarkup(createElement('span', null, value)).slice(6, -7);
const text = (key: string) =>
  escapeText(translations.t(`config_management.visual.additions.${key}`));
const server = {
  id: 'fixture-ice',
  urlsText: 'stun:stun.example.test:3478\nturn:turn.example.test:3478',
  username: 'test-user',
  credential: 'synthetic-turn-password',
};

describe('OAuth behavior configuration UI', () => {
  test('keeps six canonical tabs and places every addition in its designated section', () => {
    expect(CONFIG_SECTION_IDS).toHaveLength(6);
    const sections: Record<string, string> = {
      connectivity: render(createElement(SectionConnectivity, props)),
      network: render(createElement(SectionNetwork, props)),
      advanced: render(createElement(SectionAdvanced, props)),
      streaming: render(createElement(SectionStreaming, props)),
    };
    const additions = CONFIG_FIELD_SEARCH_INDEX.filter((entry) =>
      entry.labelKey.includes('.additions.')
    );
    expect(additions).toHaveLength(38);
    for (const entry of additions) {
      const own = sections[entry.sectionId];
      const anchor = `id="cfg-field-${entry.fieldId}"`;
      expect(own).toContain(anchor);
      expect(Object.values(sections).filter((markup) => markup.includes(anchor))).toHaveLength(1);
      expect(own).toContain(escapeText(translations.t(entry.labelKey)));
      if (entry.hintKey) expect(own).toContain(escapeText(translations.t(entry.hintKey)));
      expect(entry.yamlKeys?.join('.')).toMatch(
        /^(routing|multimedia|oauth|upstream|client|server|requests|models)\./
      );
    }
    const oauth = render(createElement(SectionOAuthBehavior, props));
    expect(oauth).toContain('<details');
    expect(oauth).toContain(text('oauthTitle'));
    expect(oauth).not.toContain('cfg-field-claudeHeaderTimezone');
  });

  test('keeps the OAuth-only scope note visible in the body and describes the group with it', () => {
    const oauth = render(createElement(SectionOAuthBehavior, props));
    // An InfoTip cannot live inside <summary>, so the summary carries the title only.
    const summary = oauth.match(/<summary\b.*?<\/summary>/)?.[0] ?? '';
    expect(summary).toContain(text('oauthTitle'));
    expect(summary).not.toContain(text('oauthHint'));
    expect(summary).not.toContain('<button');
    const details = oauth.match(/<details\b[^>]*>/)?.[0] ?? '';
    const scopeId = details.match(/aria-describedby="([^"]+)"/)?.[1];
    expect(scopeId).toBeTruthy();
    const note = oauth.match(new RegExp(`<div id="${scopeId}"[^>]*>([^<]*)</div>`))?.[1];
    expect(note).toBe(text('oauthHint'));
    // The live relay group description repeated its rows' tooltips (UDP, ICE credentials).
    expect(oauth).not.toContain(text('liveRelayHint'));
  });

  test('Google(SIWG) states the all-three requirement up front and explains the client version', () => {
    const oauth = render(createElement(SectionOAuthBehavior, props));
    const group = oauth.split(text('googleUltraHint'))[0].split('<section').pop() ?? '';
    // The requirement is a visible line under the group title, not an InfoTip.
    expect(oauth).toContain(`>${text('googleUltraHint')}</p></header>`);
    expect(group).toContain(escapeText(translations.t('auth_files.filter_google-ultra')));
    expect(group).not.toContain('data-info-tip');
    const rowOf = (fieldId: string) =>
      oauth.split(`id="cfg-field-${fieldId}"`)[1].split('id="cfg-field-')[0];
    const version = rowOf('googleUltraClientVersion');
    expect(version).toContain('data-info-tip');
    expect(version).toContain(text('googleUltraClientVersionHint'));
    const describedBy = version.match(/<input\b[^>]*aria-describedby="([^"]+)"/)?.[1];
    expect(describedBy).toBeTruthy();
    expect(version).toContain(`id="${describedBy}"`);
    for (const fieldId of ['googleUltraClientId', 'googleUltraClientSecret']) {
      expect(rowOf(fieldId)).not.toContain('data-info-tip');
    }
  });

  test('Google(SIWG) search results name the provider next to the generic field labels', () => {
    const t = (key: string) => translations.t(key);
    const results = searchConfigFields('client', t).filter((entry) =>
      entry.fieldId.startsWith('googleUltra')
    );
    expect(results.map((entry) => entry.fieldId).sort()).toEqual([
      'googleUltraClientId',
      'googleUltraClientSecret',
      'googleUltraClientVersion',
    ]);
    for (const entry of results) expect(t(entry.qualifierKey!)).toBe('Google(SIWG)');
    expect(searchConfigFields('x-goog-api-client', t).map((entry) => entry.fieldId)).toEqual([
      'googleUltraClientVersion',
    ]);
  });

  test('keeps the ICE credential note visible and the other relay notes in InfoTips', () => {
    const oauth = render(createElement(SectionOAuthBehavior, props));
    const rowOf = (fieldId: string) =>
      oauth.split(`id="cfg-field-${fieldId}"`)[1].split('id="cfg-field-')[0];
    const ice = rowOf('codexLiveMediaRelayICEServers');
    expect(ice).toContain(text('codexLiveMediaRelayICEServers.hint'));
    expect(ice).not.toContain('data-info-tip');
    expect(ice).not.toContain('visually-hidden');
    for (const fieldId of ['codexLiveMediaRelayEnabled', 'codexLiveMediaRelayPublicIP']) {
      const row = rowOf(fieldId);
      expect(row).toContain('data-info-tip');
      expect(row).toContain(text(`${fieldId}.hint`));
      expect(row).toContain('visually-hidden-focusable');
    }
  });

  test('renders labeled multi-line ICE URLs, masked credentials, and indexed removal actions', () => {
    const markup = render(
      createElement(CodexLiveICEServersEditor, {
        value: [server, { ...server, id: 'second-ice' }],
        onChange: noop,
      })
    );
    expect(markup.match(/<textarea\b/g)).toHaveLength(2);
    expect(markup).toContain(server.urlsText);
    const passwordInputs = markup.match(/<input\b[^>]*type="password"[^>]*>/g) ?? [];
    expect(passwordInputs).toHaveLength(2);
    for (const input of passwordInputs) {
      expect(input).toContain('autoComplete="new-password"');
      expect(input).toContain(`value="${server.credential}"`);
    }
    const inputs = markup.match(/<(?:input|textarea)\b[^>]*>/g) ?? [];
    expect(inputs).toHaveLength(6);
    for (const input of inputs) {
      const id = input.match(/\bid="([^"]+)"/)?.[1];
      expect(id).toBeTruthy();
      expect(markup).toContain(`for="${id}"`);
    }
    expect(markup).toContain(text('iceURLs'));
    expect(markup).toContain(text('iceUsername'));
    expect(markup).toContain(text('iceCredential'));
    expect(markup).toContain('aria-label="Remove ICE server 1"');
    expect(markup).toContain('aria-label="Remove ICE server 2"');
    expect(markup).not.toContain('{{index}}');
  });

  test('disables every editor and ICE action when configuration is read-only', () => {
    const values = { ...DEFAULT_VISUAL_VALUES, codexLiveMediaRelayICEServers: [server] };
    for (const Section of [SectionOAuthBehavior, SectionNetwork, SectionAdvanced]) {
      const markup = render(createElement(Section, { ...props, values, disabled: true }));
      const tags = markup.match(/<(?:input|textarea|button)\b[^>]*>/g) ?? [];
      // InfoTip buttons only reveal explanations, so they stay usable in read-only mode.
      const infoTips = tags.filter((tag) => tag.includes('data-info-tip'));
      const controls = tags.filter((tag) => !tag.includes('data-info-tip'));
      expect(controls.length).toBeGreaterThan(0);
      for (const control of controls) expect(control).toContain('disabled=""');
      for (const infoTip of infoTips) expect(infoTip).not.toContain('disabled');
    }
  });

  test('preserves blank string inputs and permits negative transient cooldowns', () => {
    const markup = render(createElement(SectionOAuthBehavior, props));
    for (const input of markup.match(/<input\b[^>]*type="(?:text|number)"[^>]*>/g) ?? []) {
      expect(input).toContain('value=""');
    }
    const network = render(
      createElement(SectionNetwork, {
        ...props,
        values: { ...DEFAULT_VISUAL_VALUES, transientErrorCooldownSeconds: '-1' },
      })
    );
    const input = network.match(/<input\b[^>]*value="-1"[^>]*>/)?.[0];
    expect(input).toContain('type="number"');
    expect(input).not.toContain('min=');
  });

  test('renders translated validation errors and associates the ICE error with its controls', () => {
    const markup = render(
      createElement(SectionOAuthBehavior, {
        ...props,
        values: { ...DEFAULT_VISUAL_VALUES, codexLiveMediaRelayICEServers: [server] },
        validationErrors: {
          codexStreamBootstrapTimeout: 'invalid_duration',
          codexLiveMediaRelayICEServers: 'invalid_ice_servers',
        },
      })
    );
    expect(markup).toContain(
      escapeText(translations.t('config_management.visual.validation.invalid_duration'))
    );
    expect(markup).toContain(
      escapeText(translations.t('config_management.visual.validation.invalid_ice_servers'))
    );
    const textarea = markup.match(/<textarea\b[^>]*>/)?.[0] ?? '';
    expect(textarea).toContain('aria-invalid="true"');
    const ids = textarea.match(/aria-describedby="([^"]+)"/)?.[1].split(' ') ?? [];
    expect(ids).toHaveLength(2);
    for (const id of ids) expect(markup).toContain(`id="${id}"`);
  });
});
