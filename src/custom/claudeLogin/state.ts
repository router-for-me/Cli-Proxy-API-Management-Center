/**
 * Claude login lifetime. Anthropic caps how long a Claude sign-in lasts; after that the
 * refresh token is rejected and only a new sign-in works. The PDiTO/CLIProxyAPI backend
 * reports the end as `refresh_token_expires_at` and a dead login as `requires_sign_in`.
 */

import type { AuthFileItem } from '@/types';

/** Warn this long before the login ends. */
export const LOGIN_WARNING_MS = 3 * 24 * 60 * 60 * 1000;

export type ClaudeLoginState =
  | { kind: 'none' }
  | { kind: 'expired' }
  | { kind: 'expiring'; expiresAtMs: number }
  | { kind: 'valid'; expiresAtMs: number };

export function isClaudeCredential(file: AuthFileItem): boolean {
  const provider = String(file.provider ?? file.type ?? '')
    .trim()
    .toLowerCase();
  return provider === 'claude' || provider === 'anthropic';
}

export function claudeLoginState(file: AuthFileItem, nowMs: number): ClaudeLoginState {
  if (!isClaudeCredential(file) || file.runtimeOnly === true) return { kind: 'none' };
  const raw = file['refresh_token_expires_at'];
  const parsed = typeof raw === 'string' ? Date.parse(raw) : NaN;
  const expiresAtMs = Number.isFinite(parsed) ? parsed : null;
  if (file['requires_sign_in'] === true || (expiresAtMs !== null && expiresAtMs <= nowMs)) {
    return { kind: 'expired' };
  }
  if (expiresAtMs === null) return { kind: 'none' };
  return expiresAtMs - nowMs <= LOGIN_WARNING_MS
    ? { kind: 'expiring', expiresAtMs }
    : { kind: 'valid', expiresAtMs };
}

/** The backend has given up on this login; quota errors are then a symptom, not news. */
export function claudeSignInRequired(file: AuthFileItem): boolean {
  return isClaudeCredential(file) && file['requires_sign_in'] === true;
}

/**
 * Claude redirects to http://localhost:54545/callback, which only loads when the browser runs
 * on the proxy host. Elsewhere the user pastes that address; it must belong to this session.
 */
export function isClaudeCallbackValid(value: string, state: string): boolean {
  try {
    const url = new URL(value.trim());
    const params = url.searchParams;
    const single = ['state', 'code', 'error'].every((key) => params.getAll(key).length <= 1);
    return Boolean(
      state &&
      ['http:', 'https:'].includes(url.protocol) &&
      single &&
      params.get('state')?.trim() === state &&
      (params.get('code')?.trim() || params.get('error')?.trim())
    );
  } catch {
    return false;
  }
}

/** Whole days left, rounded up, so "expires in 1 day" covers the last 24 hours. */
export function daysUntil(expiresAtMs: number, nowMs: number): number {
  return Math.max(0, Math.ceil((expiresAtMs - nowMs) / (24 * 60 * 60 * 1000)));
}
