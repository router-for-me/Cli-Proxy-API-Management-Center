import type { TFunction } from 'i18next';

const known = new Set([
  'sign_in_required',
  'expired_sign_in_required',
  'retry_scheduled',
  'awaiting_first_renewal',
  'credential_saved',
  'quota_blocked',
  'renewal_verified',
  'inference_verified',
  'loaded',
  'sign_in',
]);
export const recoveryValue = (t: TFunction, value: string) =>
  known.has(value) ? t(`recovery.${value}`) : value;
