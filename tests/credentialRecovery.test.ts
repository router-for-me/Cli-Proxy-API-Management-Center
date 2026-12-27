import { expect, spyOn, test } from 'bun:test';
import {
  captureCredentialRecovery,
  normalizeCredentialRecovery,
} from '@/services/api/credentialRecovery';
import { apiClient } from '@/services/api/client';
import { authFilesApi, normalizeAuthFilesResponse } from '@/services/api/authFiles';
import { isProblemAuthFile } from '@/features/authFiles/constants';

test('only the sign-in verdict is read; untyped flags stay unknown', () => {
  expect(normalizeCredentialRecovery({ requires_sign_in: 'true' })).toBeUndefined();
  // Stage and verification flags are reported for every v8 credential and not carried.
  expect(
    normalizeCredentialRecovery({ recovery_stage: 'loaded', inference_verified: true })
  ).toBeUndefined();
  const [file] = normalizeAuthFilesResponse({
    files: [
      {
        name: 'fixture',
        recovery_stage: 'sign_in_required',
        renewal_state: 'expired_sign_in_required',
        next_action: 'sign_in',
        requires_sign_in: true,
      },
    ],
  }).files;
  expect(file.recovery).toEqual({
    requiresSignIn: true,
    action: 'sign_in',
    renewal: 'expired_sign_in_required',
  });
  expect(isProblemAuthFile(file)).toBe(true);
});

test('a healthy v8 credential is not a problem', () => {
  const [file] = normalizeAuthFilesResponse({
    files: [
      {
        name: 'fixture',
        recovery_stage: 'loaded',
        renewal_state: 'awaiting_first_renewal',
        requires_sign_in: false,
      },
    ],
  }).files;
  expect(isProblemAuthFile(file)).toBe(false);
});

test('targeted sign-in names the credential and never asks for verification', async () => {
  const client = apiClient.captureConnection();
  const capture = spyOn(apiClient, 'captureConnection').mockReturnValue(client);
  const post = spyOn(client, 'post').mockResolvedValue({});
  const get = spyOn(client, 'get').mockResolvedValue({
    status: 'ok',
    adoption_error: 'saved, not loaded',
  });
  try {
    const api = captureCredentialRecovery({ name: 'fixture.json', authIndex: '7' }, () => true);
    await api.start();
    expect(post).toHaveBeenCalledWith('/oauth/auth-url', {
      name: 'fixture.json',
      auth_index: '7',
      is_webui: true,
    });
    // Saved but not loaded by the proxy still surfaces as an error.
    const status = await api.status('s', new AbortController().signal);
    expect(status).toEqual({ status: 'ok', error: 'saved, not loaded' });
    expect(() => captureCredentialRecovery({ name: ' ' }, () => true)).toThrow();
  } finally {
    capture.mockRestore();
    post.mockRestore();
    get.mockRestore();
  }
});

test('Daybreak eligibility and a key challenge belong only to the reporting credential', () => {
  const eligible = {
    type: 'codex',
    daybreak_blue_models: ['gpt-6-sol'],
    daybreak_revision: 'r1',
  };
  const [first, second, third, missingRevision] = normalizeAuthFilesResponse({
    files: [
      { ...eligible, name: 'a', daybreak_key_required: true },
      { ...eligible, name: 'b', daybreak_blue: true, daybreak_blue_models: [null, ''] },
      { ...eligible, name: 'c', type: 'claude' },
      { ...eligible, name: 'd', daybreak_revision: undefined },
    ],
  }).files;
  expect(first.daybreakBlue).toEqual({ enabled: false, models: ['gpt-6-sol'], revision: 'r1' });
  expect(isProblemAuthFile(first)).toBe(true);
  expect(second.daybreakBlue).toBeUndefined();
  expect(isProblemAuthFile(second)).toBe(false);
  expect(third.daybreakBlue).toBeUndefined();
  expect(missingRevision.daybreakBlue).toBeUndefined();
  expect(normalizeCredentialRecovery({ daybreak_key_required: 'true' })).toBeUndefined();
});

test('only a Daybreak change requires the revision from the open drawer', async () => {
  const patch = spyOn(apiClient, 'patch').mockResolvedValue({});
  try {
    await authFilesApi.patchFields('fixture.json', { daybreak_blue: false }, 'r1');
    expect(patch).toHaveBeenCalledWith(
      '/credentials/fields',
      { name: 'fixture.json', daybreak_blue: false },
      { headers: { 'If-Match': '"r1"' } }
    );
    await authFilesApi.patchFields('fixture.json', { note: 'keep' }, 'r1');
    expect(patch).toHaveBeenCalledWith(
      '/credentials/fields',
      { name: 'fixture.json', note: 'keep' },
      undefined
    );
    expect(() => authFilesApi.patchFields('fixture.json', { daybreak_blue: true })).toThrow();
    expect(patch).toHaveBeenCalledTimes(2);
  } finally {
    patch.mockRestore();
  }
});
