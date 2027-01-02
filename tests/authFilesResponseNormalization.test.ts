import { describe, expect, test } from 'bun:test';
import {
  canManuallyRefreshAuthFile,
  supportsAuthFileManualRefresh,
} from '@/features/authFiles/constants';
import { normalizeAuthFilesResponse } from '../src/services/api/authFiles';
import type { AuthFilesResponse } from '../src/types/authFile';

const responseWithRawFiles = (files: Array<Record<string, unknown>>): AuthFilesResponse =>
  ({ files }) as unknown as AuthFilesResponse;

describe('auth-files response normalization', () => {
  test('rejects malformed lists rather than reporting an empty credential inventory', () => {
    for (const invalid of ['<html></html>', {}, { files: null }, { files: [{}] }]) {
      expect(() => normalizeAuthFilesResponse(invalid as AuthFilesResponse)).toThrow(TypeError);
    }
    expect(normalizeAuthFilesResponse({ files: [] }).files).toEqual([]);
  });

  test('normalizes WRR weights while preserving zero and negative values', () => {
    const result = normalizeAuthFilesResponse(
      responseWithRawFiles([
        { name: 'positive.json', weight: 5 },
        { name: 'string.json', weight: '7' },
        { name: 'zero.json', weight: 0 },
        { name: 'negative.json', weight: -2 },
      ])
    );

    expect(result.files.map((file) => file.weight)).toEqual([-2, 5, 7, 0]);
  });

  test('omits missing, fractional, and unsafe WRR weights from the normalized field', () => {
    const result = normalizeAuthFilesResponse(
      responseWithRawFiles([
        { name: 'missing.json' },
        { name: 'fractional.json', weight: '1.5' },
        { name: 'unsafe.json', weight: Number.MAX_SAFE_INTEGER + 1 },
      ])
    );

    expect(result.files.map((file) => file.weight)).toEqual([undefined, undefined, undefined]);
  });

  test('applies the same safe-integer normalization to priority', () => {
    const result = normalizeAuthFilesResponse(
      responseWithRawFiles([
        { name: 'valid.json', priority: '-3' },
        { name: 'invalid.json', priority: '3.5' },
      ])
    );

    expect(result.files.map((file) => file.priority)).toEqual([undefined, -3]);
  });

  test('surfaces the trimmed account email', () => {
    const result = normalizeAuthFilesResponse(
      responseWithRawFiles([{ name: 'codex-a.json', email: '  user@example.com  ' }])
    );

    expect(result.files[0]?.email).toBe('user@example.com');
  });

  test('leaves an empty backend email as the raw empty string', () => {
    const result = normalizeAuthFilesResponse(
      responseWithRawFiles([{ name: 'kimi-1.json', email: '' }])
    );

    expect(result.files[0]?.email).toBe('');
  });

  test('normalizes project_id to projectId while keeping the raw key', () => {
    const result = normalizeAuthFilesResponse(
      responseWithRawFiles([{ name: 'vertex-a.json', project_id: ' my-proj ' }])
    );

    expect(result.files[0]?.projectId).toBe('my-proj');
    expect(result.files[0]?.project_id).toBe(' my-proj ');
  });

  test('normalizes generic plugin quota capability fields', () => {
    const result = normalizeAuthFilesResponse(
      responseWithRawFiles([{ name: 'kiro-a.json', supports_quota: true, quota_provider: 'kiro' }])
    );

    expect(result.files[0]?.supportsQuota).toBe(true);
    expect(result.files[0]?.quotaProvider).toBe('kiro');
  });

  test('recovers a non-empty email from the lower-priority duplicate entry', () => {
    const result = normalizeAuthFilesResponse(
      responseWithRawFiles([
        { name: 'codex-a.json', source: 'file', path: '/auths/codex-a.json', email: '' },
        { name: 'codex-a.json', source: 'memory', email: 'user@example.com' },
      ])
    );

    expect(result.files).toHaveLength(1);
    expect(result.files[0]?.email).toBe('user@example.com');
  });

  test('prefers the higher-scored entry when both emails are non-empty and differ', () => {
    const result = normalizeAuthFilesResponse(
      responseWithRawFiles([
        { name: 'codex-a.json', source: 'memory', email: 'stale@example.com' },
        {
          name: 'codex-a.json',
          source: 'file',
          path: '/auths/codex-a.json',
          email: 'fresh@example.com',
        },
      ])
    );

    expect(result.files[0]?.email).toBe('fresh@example.com');
  });

  test('passes account through raw without deriving a camelCase field', () => {
    const result = normalizeAuthFilesResponse(
      responseWithRawFiles([
        { name: 'gemini-apikey.json', account: 'sk-live-abcd', account_type: 'api_key' },
      ])
    );

    expect(result.files[0]?.account).toBe('sk-live-abcd');
    expect(result.files[0]?.accountType).toBeUndefined();
  });

  test('derives supportsManualRefresh for OAuth plugin credentials without exposing account_type', () => {
    const result = normalizeAuthFilesResponse(
      responseWithRawFiles([{ name: 'qwen.json', type: 'qwen', account_type: ' OAuth ' }])
    );

    expect(result.files[0]?.supportsManualRefresh).toBe(true);
    expect(result.files[0]?.accountType).toBeUndefined();
  });

  test('omits supportsManualRefresh for API-key and secret-looking account types', () => {
    const result = normalizeAuthFilesResponse(
      responseWithRawFiles([
        { name: 'api-key.json', type: 'qwen', account: 'sk-live-abcd', account_type: 'api_key' },
        {
          name: 'secret.json',
          type: 'qwen',
          account: 'sk-live-abcd',
          account_type: 'sk-live-abcd',
        },
      ])
    );

    for (const file of result.files) {
      expect(file.supportsManualRefresh).toBeUndefined();
      expect('supportsManualRefresh' in file).toBe(false);
      expect(file.accountType).toBeUndefined();
    }
  });

  test('recovers account_type oauth from a merged duplicate entry', () => {
    const result = normalizeAuthFilesResponse(
      responseWithRawFiles([
        { name: 'qwen.json', source: 'file', path: '/auths/qwen.json', account_type: '' },
        { name: 'qwen.json', source: 'memory', type: 'qwen', account_type: 'oauth' },
      ])
    );

    expect(result.files).toHaveLength(1);
    expect(result.files[0]?.supportsManualRefresh).toBe(true);
    expect(result.files[0]?.accountType).toBeUndefined();
  });

  test('canManuallyRefreshAuthFile accepts built-in providers and OAuth-capable plugins only', () => {
    expect(
      canManuallyRefreshAuthFile({ name: 'qwen.json', type: 'qwen', supportsManualRefresh: true })
    ).toBe(true);
    expect(canManuallyRefreshAuthFile({ name: 'qwen.json', type: 'qwen' })).toBe(false);
    expect(canManuallyRefreshAuthFile({ name: 'codex.json', type: 'codex' })).toBe(true);
    expect(supportsAuthFileManualRefresh('devin')).toBe(false);
  });
});
