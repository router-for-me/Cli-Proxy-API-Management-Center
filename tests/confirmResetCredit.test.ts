import { afterEach, expect, mock, spyOn, test } from 'bun:test';
import i18next from 'i18next';
import { renderToStaticMarkup } from 'react-dom/server';
import { confirmResetCredit } from '@/features/quota/providers/codex/confirmResetCredit';
import en from '@/i18n/locales/en.json';
import { useNotificationStore } from '@/stores/useNotificationStore';
import type { CodexQuotaState } from '@/types';
import { formatDateTimeValue } from '@/utils/format';

const i18n = i18next.createInstance();
await i18n.init({ lng: 'en', resources: { en: { translation: en } } });
const initial = useNotificationStore.getState();
afterEach(() => {
  mock.restore();
  useNotificationStore.setState(initial);
});

const firstExpiry = '2099-01-01T00:00:00Z';
function openConfirmation() {
  const quota: CodexQuotaState = {
    status: 'success',
    windows: [],
    rateLimitResetCredits: [
      { id: 'later', status: 'available', grantedAt: '', expiresAt: '2100-01-01T00:00:00Z' },
      { id: 'first', status: 'available', grantedAt: '', expiresAt: firstExpiry },
    ],
  };
  const redeem = mock(async (_id: string) => {});
  confirmResetCredit({ name: 'fixture.json' }, quota, i18n.t, redeem);
  return { redeem, options: useNotificationStore.getState().confirmation.options! };
}

test('defaults to earliest expiry while retaining the original reset numbers', async () => {
  const { redeem, options } = openConfirmation();
  const markup = renderToStaticMarkup(options.message);
  expect(markup).toContain('role="radiogroup"');
  expect(markup).toContain('Choose a manual reset');
  expect(markup).toContain(formatDateTimeValue(firstExpiry));
  // The explanation is carried by the InfoTip, not shown as page text.
  expect(markup).toMatch(/<span id="[^"]+" hidden="">Consumes the selected manual reset/);
  expect(markup).toContain('aria-describedby');
  expect(markup.indexOf('Reset 2')).toBeLessThan(markup.indexOf('Reset 1'));
  expect(markup.match(/checked=""/g)).toHaveLength(1);
  expect(markup.indexOf('checked=""')).toBeLessThan(markup.indexOf('Reset 2'));
  await options.onConfirm();
  expect(redeem.mock.calls).toEqual([['first']]);
});

test('warns instead of substituting another reset if the selection expires', async () => {
  const { redeem, options } = openConfirmation();
  spyOn(Date, 'now').mockReturnValue(Date.parse(firstExpiry));
  await options.onConfirm();
  expect(redeem).not.toHaveBeenCalled();
  expect(useNotificationStore.getState().notifications.at(-1)?.type).toBe('warning');
});

test('does not offer confirmation without selectable credits', () => {
  const redeem = mock(async (_id: string) => {});
  confirmResetCredit({ name: 'fixture.json' }, undefined, i18n.t, redeem);
  expect(useNotificationStore.getState().confirmation.isOpen).toBeFalse();
  expect(redeem).not.toHaveBeenCalled();
});
