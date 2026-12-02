import type { AuthFileItem, CredentialRecovery } from '@/types/authFile';
import { isRecord } from '@/utils/helpers';
import { apiClient } from './client';
import type { OAuthStartResponse } from './oauth';

export function normalizeCredentialRecovery(raw: unknown): CredentialRecovery | undefined {
  if (!isRecord(raw)) return undefined;
  const text = (key: string) =>
    typeof raw[key] === 'string' ? raw[key].trim() || undefined : undefined;
  const flag = (key: string) => (typeof raw[key] === 'boolean' ? raw[key] : undefined);
  const recovery = {
    stage: text('recovery_stage'),
    renewal: text('renewal_state'),
    action: text('next_action'),
    hint: text('recovery_hint'),
    requiresSignIn: flag('requires_sign_in'),
    saved: flag('saved'),
    adopted: flag('adopted'),
    inferenceVerified: flag('inference_verified'),
    renewalVerified: flag('renewal_verified'),
    quotaBlocked: flag('quota_blocked'),
  };
  return Object.values(recovery).some((value) => value !== undefined) ? recovery : undefined;
}

export function captureCredentialRecovery(
  file: Pick<AuthFileItem, 'name' | 'authIndex'>,
  isCurrent: () => boolean
) {
  const client = apiClient.captureConnection(isCurrent);
  const name = file.name.trim();
  if (!name) throw new TypeError('Missing credential name');
  const index = String(file.authIndex ?? '').trim();
  const target = { name, ...(index ? { auth_index: index } : {}) };
  return {
    // Leave provider selection to the backend: multi-entry plugins and Kimi domains may
    // use a different login provider than the credential's display type.
    start: (verify: boolean, model: string) =>
      client.post<OAuthStartResponse>('/oauth/auth-url', {
        ...target,
        is_webui: true,
        ...(verify
          ? { verify: true, ...(model.trim() ? { verify_model: model.trim() } : {}) }
          : {}),
      }),
    verify: async (model: string, signal: AbortSignal) => {
      try {
        const res = await client.post<{ verified?: boolean; credential?: unknown }>(
          '/credentials/verify',
          { ...target, ...(model.trim() ? { model: model.trim() } : {}) },
          { signal }
        );
        return {
          verified: res.verified === true,
          recovery: normalizeCredentialRecovery(res.credential) ?? normalizeCredentialRecovery(res),
        };
      } catch (err) {
        const data = isRecord(err) ? err.data : undefined;
        if (!isRecord(data) || data.verified !== false) throw err;
        return {
          verified: false,
          error: typeof data.error === 'string' ? data.error : undefined,
          recovery:
            normalizeCredentialRecovery(data.credential) ?? normalizeCredentialRecovery(data),
        };
      }
    },
    status: async (state: string, signal: AbortSignal) => {
      const res = await client.get<{
        status: string;
        error?: string;
        verification_error?: string;
        adoption_error?: string;
      }>('/oauth/status', { params: { state }, signal });
      return {
        status: res.status,
        error: res.error || res.verification_error || res.adoption_error,
        recovery: normalizeCredentialRecovery(res),
      };
    },
    callback: (redirectUrl: string, signal: AbortSignal) =>
      client.post('/oauth/callback', { redirect_url: redirectUrl }, { signal }),
    cancel: (state: string) => client.delete('/oauth/session', { params: { state } }),
  };
}
