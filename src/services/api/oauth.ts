/**
 * OAuth and device-code login API
 */

import { apiClient } from './client';
import {
  isManagementOAuthProviderKey,
  normalizeManagementOAuthProviderKey,
} from '@/utils/providerKeys';
import { ANTIGRAVITY_ENTERPRISE_AUTH_MODE } from '@/utils/quota/constants';

export type BuiltInOAuthProvider =
  | 'codex'
  | 'anthropic'
  | 'antigravity'
  | 'google-ultra'
  | 'kimi'
  | 'kimi-ai'
  | 'xai'
  | 'devin'
  | 'meta'
  | 'copilot';

export interface OAuthStartResponse {
  url: string;
  state?: string;
  user_code?: string;
  flow?: string;
  expires_in?: number;
  /** Antigravity only: the account type the backend will complete this session as. */
  auth_mode?: string;
  /** Antigravity enterprise only: the project whose licence the backend will verify. */
  project_id?: string;
}

/** The backend started a login without acknowledging the enterprise mode that was requested. */
export class EnterpriseLoginUnsupportedError extends Error {
  constructor() {
    super('The server did not acknowledge the enterprise login');
    this.name = 'EnterpriseLoginUnsupportedError';
  }
}

export const isEnterpriseLoginUnsupportedError = (error: unknown): boolean =>
  error instanceof EnterpriseLoginUnsupportedError;

export interface OAuthCallbackResponse {
  status: 'ok';
}

export interface OAuthCancelResponse {
  status: 'ok';
  cancelled: boolean;
}

const WEBUI_SUPPORTED = new Set<string>([
  'codex',
  'claude',
  'antigravity',
  'google-ultra',
  'xai',
  'devin',
]);

const normalizeProviderForManagementPath = (provider: string): string => {
  const key = normalizeManagementOAuthProviderKey(provider);
  if (!isManagementOAuthProviderKey(key)) {
    throw new Error('Invalid OAuth provider');
  }
  return key === 'anthropic' ? 'claude' : key;
};

export interface OAuthStartOptions {
  /**
   * Session-only proxy for this login and the credential it produces. The backend accepts it
   * only in a POST body; blank values keep the original GET request.
   */
  proxyUrl?: string;
  /**
   * Antigravity only: sign in as a Google enterprise subscription licensed on this Google Cloud
   * project. The backend then skips consumer onboarding and verifies the licence instead.
   */
  antigravityEnterpriseProject?: string;
}

/**
 * A backend that predates enterprise login accepts auth_mode and project_id, ignores them and
 * starts a consumer login. Only a response that echoes the enterprise mode is an enterprise
 * session; any other session is cancelled and the login refused.
 */
const requireEnterpriseAcknowledgment = async (
  response: OAuthStartResponse
): Promise<OAuthStartResponse> => {
  const mode = typeof response?.auth_mode === 'string' ? response.auth_mode : '';
  if (mode.trim().toLowerCase() === ANTIGRAVITY_ENTERPRISE_AUTH_MODE) return response;
  const state = typeof response?.state === 'string' ? response.state.trim() : '';
  if (state) {
    // Best effort: the refusal stands whether or not the cancel succeeds.
    await apiClient.delete('/oauth/session', { params: { state } }).catch(() => {});
  }
  throw new EnterpriseLoginUnsupportedError();
};

export interface SiwcBindResponse {
  status: 'ok';
  url: string;
  state: string;
  flow: 'siwc_bind';
  expires_in: number;
}

export const oauthApi = {
  startSiwcBind: (name: string, signal?: AbortSignal) =>
    apiClient.post<SiwcBindResponse>('/oauth/siwc/bind', { name }, signal ? { signal } : undefined),

  startAuth: (provider: string, signal?: AbortSignal, options: OAuthStartOptions = {}) => {
    const providerKey = normalizeProviderForManagementPath(provider);
    const params: Record<string, string | boolean> = { provider: providerKey };
    if (WEBUI_SUPPORTED.has(providerKey)) {
      params.is_webui = true;
    }
    const proxyUrl = options.proxyUrl?.trim();
    const enterpriseProject =
      providerKey === 'antigravity' ? options.antigravityEnterpriseProject?.trim() : undefined;
    if (proxyUrl || enterpriseProject) {
      // The backend rejects proxy_url in the query string, so everything moves to the body.
      // Enterprise options travel the same way to keep the project out of the URL.
      const started = apiClient.post<OAuthStartResponse>(
        '/oauth/auth-url',
        {
          ...params,
          ...(enterpriseProject
            ? { auth_mode: ANTIGRAVITY_ENTERPRISE_AUTH_MODE, project_id: enterpriseProject }
            : {}),
          ...(proxyUrl ? { proxy_url: proxyUrl } : {}),
        },
        signal ? { signal } : undefined
      );
      return enterpriseProject ? started.then(requireEnterpriseAcknowledgment) : started;
    }
    return apiClient.get<OAuthStartResponse>('/oauth/auth-url', {
      params,
      ...(signal ? { signal } : {}),
    });
  },

  getAuthStatus: (state: string, signal?: AbortSignal) =>
    apiClient.get<{ status: 'ok' | 'wait' | 'error'; error?: string }>(`/oauth/status`, {
      params: { state },
      ...(signal ? { signal } : {}),
    }),

  cancelSession: (state: string, signal?: AbortSignal) =>
    apiClient.delete<OAuthCancelResponse>('/oauth/session', {
      params: { state },
      ...(signal ? { signal } : {}),
    }),

  submitCallback: (provider: string, redirectUrl: string, signal?: AbortSignal) => {
    const providerKey = normalizeProviderForManagementPath(provider);
    return apiClient.post<OAuthCallbackResponse>(
      '/oauth/callback',
      { provider: providerKey, redirect_url: redirectUrl },
      signal ? { signal } : undefined
    );
  },
};

/** Start and cleanup must use the same connection, even after the dialog closes. */
export function captureSiwcBindingApi() {
  const client = apiClient.captureConnection();
  return {
    start: (name: string) => client.post<SiwcBindResponse>('/oauth/siwc/bind', { name }),
    cancel: (state: string) => client.delete('/oauth/session', { params: { state } }),
  };
}
