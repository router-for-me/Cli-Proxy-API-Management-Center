import { afterEach, expect, mock, spyOn, test } from 'bun:test';
import i18next from 'i18next';
import { confirmResetCredit } from '@/features/quota/providers/codex/confirmResetCredit';
import en from '@/i18n/locales/en.json';
import { useNotificationStore } from '@/stores/useNotificationStore';
import type { CodexQuotaState } from '@/types';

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

// Fork: no picker. The confirmation is the plain message and always spends the soonest expiry.
test('spends the earliest-expiring reset without a picker', async () => {
  const { redeem, options } = openConfirmation();
  expect(options.message).toBe(
    'This will consume 1 manual reset to reset the Codex quota for "fixture.json". Continue?'
  );
  await options.onConfirm();
  expect(redeem.mock.calls).toEqual([['first']]);
});

test('spends the next-soonest reset if the earliest expires before confirming', async () => {
  const { redeem, options } = openConfirmation();
  spyOn(Date, 'now').mockReturnValue(Date.parse(firstExpiry));
  await options.onConfirm();
  expect(redeem.mock.calls).toEqual([['later']]);
});

test('warns instead of redeeming if every reset expires before confirming', async () => {
  const { redeem, options } = openConfirmation();
  spyOn(Date, 'now').mockReturnValue(Date.parse('2100-01-01T00:00:00Z'));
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
