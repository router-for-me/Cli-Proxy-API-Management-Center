import { expect, spyOn, test } from 'bun:test';
import {
  captureCredentialRecovery,
  normalizeCredentialRecovery,
} from '@/services/api/credentialRecovery';
import { apiClient } from '@/services/api/client';
import { normalizeAuthFilesResponse } from '@/services/api/authFiles';
import { isProblemAuthFile } from '@/features/authFiles/constants';

test('missing fields remain unknown; flags and independently reported stages are not inferred', () => {
  expect(normalizeCredentialRecovery({ inference_verified: 'false' })).toBeUndefined();
  const [file] = normalizeAuthFilesResponse({
    files: [
      { name: 'fixture', recovery_stage: 'future_stage', next_action: 'sign_in', adopted: false },
    ],
  }).files;
  expect(file.recovery).toMatchObject({ stage: 'future_stage', action: 'sign_in', adopted: false });
  expect(file.recovery?.inferenceVerified).toBeUndefined();
  expect(isProblemAuthFile(file)).toBe(true);
});

test('ordinary targeted sign-in never verifies; explicit verification uses model, not verify_model', async () => {
  const client = apiClient.captureConnection();
  const capture = spyOn(apiClient, 'captureConnection').mockReturnValue(client);
  const post = spyOn(client, 'post').mockResolvedValue({ verified: false });
  try {
    const api = captureCredentialRecovery({ name: 'fixture.json', authIndex: '7' }, () => true);
    await api.start(false, 'ignored');
    expect(post).toHaveBeenCalledWith('/oauth/auth-url', {
      name: 'fixture.json',
      auth_index: '7',
      is_webui: true,
    });
    const signal = new AbortController().signal;
    expect((await api.verify(' model ', signal)).verified).toBe(false);
    expect(post).toHaveBeenCalledWith(
      '/credentials/verify',
      { name: 'fixture.json', auth_index: '7', model: 'model' },
      { signal }
    );
    expect(() => captureCredentialRecovery({ name: ' ' }, () => true)).toThrow();
  } finally {
    capture.mockRestore();
    post.mockRestore();
  }
});
