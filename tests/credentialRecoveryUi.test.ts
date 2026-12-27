import { beforeAll, expect, test } from 'bun:test';
import i18n from '@/i18n';
import { needsRecoverySignIn, recoverySignInLabel } from '@/features/authFiles/recoveryValue';

beforeAll(async () => {
  await i18n.changeLanguage('en');
});

test('only the backend sign-in verdict asks for attention', () => {
  expect(needsRecoverySignIn({ requiresSignIn: false, renewal: 'awaiting_first_renewal' })).toBe(
    false
  );
  expect(needsRecoverySignIn({ requiresSignIn: true })).toBe(true);
  expect(needsRecoverySignIn({ action: 'sign_in' })).toBe(true);
  expect(needsRecoverySignIn(undefined)).toBe(false);
});

test('an expired sign-in says why; otherwise the plain request', () => {
  expect(recoverySignInLabel(i18n.t, { requiresSignIn: true })).toBe('Sign-in required');
  expect(
    recoverySignInLabel(i18n.t, { requiresSignIn: true, renewal: 'expired_sign_in_required' })
  ).toBe('Expired; sign in again');
});

test('a hardware-key challenge asks for targeted sign-in without claiming expiration', () => {
  const recovery = { requiresSignIn: false, daybreakKeyRequired: true };
  expect(needsRecoverySignIn(recovery)).toBe(true);
  expect(recoverySignInLabel(i18n.t, recovery)).toBe('Daybreak requires a hardware key');
});
