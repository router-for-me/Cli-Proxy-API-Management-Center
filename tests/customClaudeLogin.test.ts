import { beforeAll, describe, expect, test } from 'bun:test';
import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { I18nextProvider } from 'react-i18next';
import i18n from '@/i18n';
import type { AuthFileItem } from '@/types';
import { ClaudeLoginNotice } from '@/custom/claudeLogin/ClaudeLoginNotice';
import {
  claudeLoginState,
  claudeSignInRequired,
  daysUntil,
  isClaudeCallbackValid,
  LOGIN_WARNING_MS,
} from '@/custom/claudeLogin/state';

const DAY = 24 * 60 * 60 * 1000;
const NOW = Date.parse('2026-12-01T00:00:00Z');

const claude = (extra: Partial<AuthFileItem> & Record<string, unknown> = {}): AuthFileItem => ({
  name: 'claude-a.json',
  provider: 'claude',
  type: 'claude',
  ...extra,
});

describe('Claude login state', () => {
  test('ignores other providers and logins without an expiry', () => {
    expect(claudeLoginState(claude(), NOW)).toEqual({ kind: 'none' });
    expect(
      claudeLoginState(
        { name: 'codex.json', provider: 'codex', requires_sign_in: true } as AuthFileItem,
        NOW
      )
    ).toEqual({ kind: 'none' });
  });

  test('a rejected login is expired whatever the date says', () => {
    const file = claude({
      requires_sign_in: true,
      refresh_token_expires_at: new Date(NOW + 20 * DAY).toISOString(),
    });
    expect(claudeLoginState(file, NOW)).toEqual({ kind: 'expired' });
    expect(claudeSignInRequired(file)).toBe(true);
  });

  test('a past expiry is expired before the backend notices', () => {
    const file = claude({ refresh_token_expires_at: new Date(NOW - 1000).toISOString() });
    expect(claudeLoginState(file, NOW).kind).toBe('expired');
    expect(claudeSignInRequired(file)).toBe(false);
  });

  test('warns inside the warning window and is quiet before it', () => {
    const soon = NOW + LOGIN_WARNING_MS;
    const later = NOW + LOGIN_WARNING_MS + 1;
    expect(
      claudeLoginState(claude({ refresh_token_expires_at: new Date(soon).toISOString() }), NOW)
    ).toEqual({ kind: 'expiring', expiresAtMs: soon });
    expect(
      claudeLoginState(claude({ refresh_token_expires_at: new Date(later).toISOString() }), NOW)
    ).toEqual({ kind: 'valid', expiresAtMs: later });
  });

  test('ignores an unparseable expiry', () => {
    expect(claudeLoginState(claude({ refresh_token_expires_at: 'soon' }), NOW)).toEqual({
      kind: 'none',
    });
  });

  test('counts partial days as a whole day', () => {
    expect(daysUntil(NOW + 1, NOW)).toBe(1);
    expect(daysUntil(NOW + DAY, NOW)).toBe(1);
    expect(daysUntil(NOW + DAY + 1, NOW)).toBe(2);
    expect(daysUntil(NOW - DAY, NOW)).toBe(0);
  });
});

describe('Claude callback address', () => {
  test('accepts the localhost redirect for this session', () => {
    expect(isClaudeCallbackValid('http://localhost:54545/callback?code=abc&state=s1', 's1')).toBe(
      true
    );
    expect(
      isClaudeCallbackValid(' http://localhost:54545/callback?error=access_denied&state=s1 ', 's1')
    ).toBe(true);
  });

  test('rejects another session, missing code, duplicates and non-URLs', () => {
    expect(isClaudeCallbackValid('http://localhost:54545/callback?code=a&state=s2', 's1')).toBe(
      false
    );
    expect(isClaudeCallbackValid('http://localhost:54545/callback?state=s1', 's1')).toBe(false);
    expect(
      isClaudeCallbackValid('http://localhost:54545/callback?code=a&code=b&state=s1', 's1')
    ).toBe(false);
    expect(isClaudeCallbackValid('code=a&state=s1', 's1')).toBe(false);
    expect(isClaudeCallbackValid('http://localhost:54545/callback?code=a&state=', '')).toBe(false);
  });
});

describe('Claude login notice', () => {
  beforeAll(async () => {
    await i18n.changeLanguage('en');
  });

  const render = (file: AuthFileItem, showValid = false) =>
    renderToStaticMarkup(
      createElement(
        I18nextProvider,
        { i18n },
        createElement(ClaudeLoginNotice, { file, showValid })
      )
    );

  test('an expired login offers to sign in again', () => {
    const markup = render(claude({ requires_sign_in: true }));
    expect(markup).toContain('Claude login expired');
    expect(markup).toContain('Sign in again');
    expect(markup).toContain('role="alert"');
  });

  test('a login ending soon warns with the day count', () => {
    const markup = render(
      claude({ refresh_token_expires_at: new Date(Date.now() + 2 * DAY - 60_000).toISOString() })
    );
    expect(markup).toContain('Claude login ends in 2 days');
    expect(markup).toContain('Sign in again');
  });

  test('a healthy login is shown only where asked', () => {
    const file = claude({
      refresh_token_expires_at: new Date(Date.now() + 20 * DAY).toISOString(),
    });
    expect(render(file)).toBe('');
    expect(render(file, true)).toContain('Login valid until');
  });

  test('other providers render nothing', () => {
    expect(
      render({ name: 'codex.json', provider: 'codex', requires_sign_in: true } as AuthFileItem)
    ).toBe('');
  });
});
