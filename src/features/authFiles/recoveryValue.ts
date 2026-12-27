import type { TFunction } from 'i18next';
import type { AuthFileItem, CredentialRecovery } from '@/types/authFile';

/**
 * Renewal failures and Daybreak hardware-key challenges both use this proxy's
 * targeted sign-in. A hardware-key challenge does not invalidate ordinary access.
 */
export const needsRecoverySignIn = (recovery: CredentialRecovery | undefined): boolean =>
  recovery?.daybreakKeyRequired === true ||
  recovery?.requiresSignIn === true ||
  recovery?.action === 'sign_in';

export const fileNeedsRecoverySignIn = (file: Pick<AuthFileItem, 'recovery'>) =>
  needsRecoverySignIn(file.recovery);

export const recoverySignInLabel = (t: TFunction, recovery: CredentialRecovery | undefined) => {
  if (recovery?.daybreakKeyRequired) return t('recovery.daybreak_key_required');
  return t(
    recovery?.renewal === 'expired_sign_in_required'
      ? 'recovery.expired_sign_in_required'
      : 'recovery.sign_in_required'
  );
};
