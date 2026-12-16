import { beforeAll, describe, expect, test } from 'bun:test';
import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import i18n from '@/i18n';
import { ClaudeResetGrantDetails } from '@/features/quota/providers/claude/ClaudeResetGrantDetails';
import { bindQuotaClasses, QUOTA_CLASS_KEYS } from '@/features/quota/types';
import type { AnthropicResetGrant } from '@/services/api/claudeResetGrants';
import { formatInstantShort } from '@/utils/quota';
import { resolveTimeZoneLabel } from '@/utils/time/timezone';

const classes = bindQuotaClasses(
  Object.fromEntries(QUOTA_CLASS_KEYS.map((key) => [key, key])),
  'test-host'
);
const expiry = Date.now() + 11 * 86400_000;
const grant = (overrides: Partial<AnthropicResetGrant> = {}): AnthropicResetGrant => ({
  id: 'launch',
  label: 'Launch',
  resetsTotal: 3,
  resetsLeft: 2,
  startsAt: null,
  endsAt: new Date(expiry).toISOString(),
  clears: ['five_hour'],
  paused: false,
  usableNow: true,
  useRequiresLimit: true,
  percentUsed: {},
  ...overrides,
});
const render = (grants: AnthropicResetGrant[]) =>
  renderToStaticMarkup(createElement(ClaudeResetGrantDetails, { grants, classes }));

beforeAll(async () => {
  await i18n.changeLanguage('en');
});

describe('Claude reset grant details', () => {
  test('uses Codex detail classes, timezone, remaining count and live relative date', () => {
    const markup = render([grant()]);
    expect(markup).toContain('class="codexResetCredits"');
    expect(markup).toContain('class="codexResetCreditRow"');
    expect(markup).toContain(resolveTimeZoneLabel());
    expect(markup).toContain('5-hour reset · 2 / 3 resets remaining');
    expect(markup).toContain('title="Launch"');
    expect(markup).toContain(formatInstantShort(expiry));
    expect(markup).toContain('class="quotaResetRelative"');
    expect(markup).toContain('in 11 days');
  });

  test('hides empty and spent grants', () => {
    expect(render([])).toBe('');
    expect(render([grant({ resetsLeft: 0 })])).toBe('');
    expect(render([grant(), grant({ id: 'spent', label: 'Spent', resetsLeft: 0 })])).not.toContain(
      'Spent'
    );
  });

  test('sorts by deadline without mutating input and keeps unknown dates last', () => {
    const grants = [
      grant({ id: 'unknown', label: 'Unknown', endsAt: null }),
      grant({ id: 'later', label: 'Later', endsAt: new Date(expiry + 86400_000).toISOString() }),
      grant({ id: 'first', label: 'First' }),
    ];
    const markup = render(grants);
    expect(markup.indexOf('First')).toBeLessThan(markup.indexOf('Later'));
    expect(markup.indexOf('Later')).toBeLessThan(markup.indexOf('Unknown'));
    expect(markup).toContain('Expiry unknown');
    expect(grants.map((item) => item.id)).toEqual(['unknown', 'later', 'first']);
  });

  test('keeps paused and expired unspent grants visible without implying usability', () => {
    const markup = render([
      grant({ paused: true, usableNow: false, endsAt: '2020-01-01T00:00:00Z' }),
    ]);
    expect(markup).toContain(formatInstantShort(Date.parse('2020-01-01T00:00:00Z')));
    expect(markup).not.toContain('<button');
  });

  test('names weekly and Fable grants by the windows they clear', () => {
    const markup = render([
      grant({
        id: 'weekly',
        label: 'One full limit reset (November 2026)',
        resetsTotal: 1,
        resetsLeft: 1,
        clears: ['seven_day', 'seven_day_overage_included'],
        resetType: 'full',
      }),
      grant({
        id: 'fable',
        label: 'New model launch: one Fable reset',
        resetsTotal: 1,
        resetsLeft: 1,
        clears: ['seven_day_overage_included'],
        endsAt: new Date(expiry + 90 * 86400_000).toISOString(),
      }),
    ]);
    expect(markup).toContain('>Weekly reset</span>');
    expect(markup).toContain('>Fable reset</span>');
    expect(markup.indexOf('Weekly reset')).toBeLessThan(markup.indexOf('Fable reset'));
    // A single-use grant needs no count; the provider's wording stays in the tooltip.
    expect(markup).not.toContain('resets remaining');
    expect(markup).toContain('title="One full limit reset (November 2026)"');
    expect(markup).toContain('title="New model launch: one Fable reset"');
  });

  test('a Fable give-back grant stays a Fable reset whatever else it lists', () => {
    const markup = render([grant({ clears: ['seven_day'], givesBackWeekly: true })]);
    expect(markup).toContain('Fable reset');
    expect(markup).not.toContain('Weekly reset');
  });

  test('falls back to the declared type, then to the provider label', () => {
    expect(render([grant({ clears: [], resetType: 'full' })])).toContain('Full reset');
    const markup = render([grant({ clears: [], label: 'Mystery grant' })]);
    expect(markup).toContain('Mystery grant · 2 / 3 resets remaining');
  });

  test('translates fallback labels', () => {
    const markup = render([grant({ label: '', clears: [], endsAt: null })]);
    expect(markup).toContain(i18n.t('claude_reset.grant_number', { index: 1 }));
    expect(markup).toContain(i18n.t('claude_reset.expiry_unknown'));
    expect(markup).not.toContain('claude_reset.');
  });
});
