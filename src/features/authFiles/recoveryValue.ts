import type { TFunction } from 'i18next';
import type { AuthFileItem, CredentialRecovery } from '@/types/authFile';

/**
 * The backend's own verdict: automatic renewal hit a terminal rejection and only a sign-in on
 * this instance can fix it. `next_action: sign_in` is only sent alongside it. v8 reports the
 * other recovery fields for every credential, so nothing else earns a prompt.
 */
export const needsRecoverySignIn = (recovery: CredentialRecovery | undefined): boolean =>
  recovery?.requiresSignIn === true || recovery?.action === 'sign_in';

export const fileNeedsRecoverySignIn = (file: Pick<AuthFileItem, 'recovery'>) =>
  needsRecoverySignIn(file.recovery);

/** "Expired" tells why sign-in is needed; otherwise the plain request. */
export const recoverySignInLabel = (t: TFunction, recovery: CredentialRecovery | undefined) =>
  t(
    recovery?.renewal === 'expired_sign_in_required'
      ? 'recovery.expired_sign_in_required'
      : 'recovery.sign_in_required'
  );
