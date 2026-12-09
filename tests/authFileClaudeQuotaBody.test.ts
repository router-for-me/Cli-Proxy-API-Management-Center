import { beforeAll, describe, expect, test } from 'bun:test';
import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import i18n from '@/i18n';
import { AuthFileClaudeQuotaBody } from '@/features/authFiles/components/AuthFileClaudeQuotaBody';
import { QUOTA_CLASS_KEYS, bindQuotaClasses } from '@/features/quota/types';
import { DAY_MS } from '@/utils/time/durations';
import type { AuthFileItem, ClaudeQuotaState } from '@/types';

const classes = bindQuotaClasses(
  Object.fromEntries(QUOTA_CLASS_KEYS.map((key) => [key, key])),
  'test-host'
);
const file = { name: 'claude-account.json', type: 'claude', auth_index: 'idx-1' } as AuthFileItem;
const quota = (status: ClaudeQuotaState['status']): ClaudeQuotaState => ({
  status,
  planType: 'plan_max_20x',
  windows: [
    {
      id: 'seven_day',
      label: 'Weekly limit',
      usedPercent: 63,
      resetLabel: '12-11 04:00',
      resetAtMs: Date.now() + DAY_MS,
      periodHours: 168,
    },
  ],
});
const render = (state: ClaudeQuotaState) =>
  renderToStaticMarkup(
    createElement(AuthFileClaudeQuotaBody, {
      file,
      quota: state,
      classes,
      disabled: false,
      onRefresh: () => {},
    })
  );

beforeAll(async () => {
  await i18n.changeLanguage('en');
});

describe('auth-file Claude quota body', () => {
  test('adds the banked-reset count to the plan row beside the usage windows', () => {
    const markup = render(quota('success'));
    expect(markup).toContain('Weekly limit');
    expect(markup).toContain('Resets remaining');
    // The grant read starts after mount, so the count is unknown on first render.
    expect(markup).toMatch(/Resets remaining<\/span><span class="codexPlanValue">--</);
    expect(markup).not.toContain('<button');
    expect(markup).not.toContain('claude_reset.');
  });

  test('shows no reset details while usage is being refreshed', () => {
    const markup = render(quota('loading'));
    expect(markup).toContain('Weekly limit');
    expect(markup).not.toContain('Resets remaining');
  });
});
