/**
 * Google enterprise subscriptions for Antigravity: login options, credential identification,
 * quota source and plan display.
 *
 * Backend contract (CLIProxyAPI): `resolveAntigravityLoginOptions` reads `auth_mode` and
 * `project_id` from the login start body; the v8 credential listing exposes `auth_mode`; the
 * Business AICode binds the licensed project and licence location in the quota path and needs the
 * licence tier, so the dashboard reads the licence before the quota.
 */

import { afterEach, beforeAll, describe, expect, spyOn, test } from 'bun:test';
import { readFileSync } from 'node:fs';
import axios, { type AxiosResponse, type InternalAxiosRequestConfig } from 'axios';
import type { TFunction } from 'i18next';
import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { MemoryRouter } from 'react-router-dom';
import i18n from '@/i18n';
import { apiClient } from '@/services/api/client';
import { EnterpriseLoginUnsupportedError, oauthApi } from '@/services/api/oauth';
import { normalizeAuthFilesResponse } from '@/services/api/authFiles';
import {
  antigravitySubscriptionApi,
  apiCallApi,
  type ApiCallRequest,
  type ApiCallResult,
} from '@/services/api';
import { OAuthPage } from '@/features/oauth/OAuthPage';
import { AntigravityEnterpriseDialog } from '@/features/oauth/components/AntigravityEnterpriseDialog';
import { OAuthFlowDialog } from '@/features/oauth/components/OAuthFlowDialog';
import {
  checkEnterpriseProjectId,
  isInvalidEnterpriseProjectError,
} from '@/features/oauth/antigravityEnterprise';
import { ANTIGRAVITY_CONFIG } from '@/features/quota/providers/antigravity/data';
import { AntigravityQuotaBody } from '@/features/quota/providers/antigravity/AntigravityQuotaBody';
import { resolveAntigravityCardTier } from '@/features/quota/cardTier';
import { QUOTA_CLASS_KEYS, bindQuotaClasses } from '@/features/quota/types';
import { getStatusFromError, isAntigravityEnterpriseFile } from '@/utils/quota';
import type { AntigravityQuotaState, AuthFilesResponse } from '@/types';

const ENTERPRISE = 'business_licensed_enterprise';
const PROJECT = 'acme-gemini-prod';
const t = ((key: string) => key) as unknown as TFunction;

const restorers: Array<() => void> = [];
afterEach(() => {
  while (restorers.length) restorers.pop()!();
});

beforeAll(async () => {
  await i18n.changeLanguage('en');
});

describe('enterprise project ID validation mirrors the backend', () => {
  test('accepts a bare ID or a projects/ resource name and returns the bare ID', () => {
    for (const raw of [PROJECT, `  ${PROJECT}\n`, `projects/${PROJECT}`, `Projects/${PROJECT}`]) {
      expect(checkEnterpriseProjectId(raw)).toEqual({ kind: 'valid', projectId: PROJECT });
    }
    expect(checkEnterpriseProjectId('a1234b')).toEqual({ kind: 'valid', projectId: 'a1234b' });
  });

  test('rejects malformed and placeholder projects', () => {
    for (const raw of [
      'short', // fewer than 6 characters
      'Acme-Gemini-Prod', // uppercase
      '1acme-project', // must start with a letter
      'acme-project-', // must not end with a hyphen
      'acme project',
      'acme_project',
      `projects/${PROJECT}/locations/global`,
      `a${'b'.repeat(30)}`, // longer than 30 characters
      'default-cli-project',
      'outside-of-project',
      'agy-sobi-project',
    ]) {
      expect(checkEnterpriseProjectId(raw)).toEqual({ kind: 'invalid' });
    }
    expect(checkEnterpriseProjectId(' \t')).toEqual({ kind: 'empty' });
  });

  test('recognizes the backend refusing the project', () => {
    expect(isInvalidEnterpriseProjectError({ status: 400, message: 'invalid project_id' })).toBe(
      true
    );
    expect(
      isInvalidEnterpriseProjectError({
        status: 400,
        apiCode: 'project_id is required for enterprise login',
      })
    ).toBe(true);
    expect(isInvalidEnterpriseProjectError({ status: 400, message: 'invalid auth_mode' })).toBe(
      false
    );
    expect(isInvalidEnterpriseProjectError({ status: 500, message: 'invalid project_id' })).toBe(
      false
    );
    expect(isInvalidEnterpriseProjectError(new Error('invalid project_id'))).toBe(false);
  });
});

describe('oauthApi.startAuth enterprise contract', () => {
  const ACKNOWLEDGED = { auth_mode: ENTERPRISE, project_id: PROJECT };
  const capture = (extra: Record<string, unknown> = ACKNOWLEDGED) => {
    const sent: Array<{ method: string; uri: string; body: unknown }> = [];
    const adapter = async (config: InternalAxiosRequestConfig): Promise<AxiosResponse> => {
      sent.push({
        method: String(config.method).toUpperCase(),
        uri: axios.getUri(config),
        body: typeof config.data === 'string' ? JSON.parse(config.data) : config.data,
      });
      return {
        config,
        data: {
          status: 'ok',
          url: 'https://accounts.google.com/o/oauth2/auth',
          state: 'st',
          ...extra,
        },
        status: 200,
        statusText: 'OK',
        headers: {},
      };
    };
    const realGet = apiClient.get.bind(apiClient);
    const realPost = apiClient.post.bind(apiClient);
    const get = spyOn(apiClient, 'get').mockImplementation((url, config) =>
      realGet(url, { ...config, adapter })
    );
    const post = spyOn(apiClient, 'post').mockImplementation((url, data, config) =>
      realPost(url, data, { ...config, adapter })
    );
    const realDelete = apiClient.delete.bind(apiClient);
    const del = spyOn(apiClient, 'delete').mockImplementation((url, config) =>
      realDelete(url, { ...config, adapter })
    );
    restorers.push(
      () => get.mockRestore(),
      () => post.mockRestore(),
      () => del.mockRestore()
    );
    return sent;
  };

  test('an enterprise login posts auth_mode and project_id in the body, never the URL', async () => {
    const sent = capture();
    await oauthApi.startAuth('antigravity', undefined, {
      antigravityEnterpriseProject: ` ${PROJECT} `,
    });
    await oauthApi.startAuth('antigravity', undefined, {
      antigravityEnterpriseProject: PROJECT,
      proxyUrl: 'http://proxy.example.com:8080',
    });
    expect(sent).toEqual([
      {
        method: 'POST',
        uri: '/oauth/auth-url',
        body: {
          provider: 'antigravity',
          is_webui: true,
          auth_mode: ENTERPRISE,
          project_id: PROJECT,
        },
      },
      {
        method: 'POST',
        uri: '/oauth/auth-url',
        body: {
          provider: 'antigravity',
          is_webui: true,
          auth_mode: ENTERPRISE,
          project_id: PROJECT,
          proxy_url: 'http://proxy.example.com:8080',
        },
      },
    ]);
  });

  test('a personal login and other providers keep the original request', async () => {
    const sent = capture();
    await oauthApi.startAuth('antigravity');
    await oauthApi.startAuth('antigravity', undefined, { antigravityEnterpriseProject: '  ' });
    // The option is Antigravity-only: another provider must not gain enterprise fields.
    await oauthApi.startAuth('codex', undefined, { antigravityEnterpriseProject: PROJECT });
    expect(sent.map(({ method, uri, body }) => [method, uri, body])).toEqual([
      ['GET', '/oauth/auth-url?provider=antigravity&is_webui=true', undefined],
      ['GET', '/oauth/auth-url?provider=antigravity&is_webui=true', undefined],
      ['GET', '/oauth/auth-url?provider=codex&is_webui=true', undefined],
    ]);
  });

  // A backend that predates enterprise login answers 200, ignores the options and would run a
  // consumer login. Without its acknowledgment the session is cancelled and the login refused.
  test.each([
    ['ignores the options', {}],
    ['acknowledges a consumer login', { auth_mode: 'personal_consumer' }],
    ['returns a malformed acknowledgment', { auth_mode: 42 }],
  ])('a backend that %s is refused and its session cancelled', async (_name, extra) => {
    const sent = capture(extra);
    await expect(
      oauthApi.startAuth('antigravity', undefined, { antigravityEnterpriseProject: PROJECT })
    ).rejects.toBeInstanceOf(EnterpriseLoginUnsupportedError);
    expect(sent.map(({ method, uri }) => [method, uri])).toEqual([
      ['POST', '/oauth/auth-url'],
      ['DELETE', '/oauth/session?state=st'],
    ]);
  });

  test('the acknowledgment is matched without regard to case or padding', async () => {
    capture({ auth_mode: ' Business_Licensed_Enterprise ' });
    const res = await oauthApi.startAuth('antigravity', undefined, {
      antigravityEnterpriseProject: PROJECT,
    });
    expect(res.state).toBe('st');
  });

  test('a login that asked for no enterprise mode needs no acknowledgment', async () => {
    const sent = capture({});
    await oauthApi.startAuth('antigravity', undefined, {
      proxyUrl: 'http://proxy.example.com:8080',
    });
    await oauthApi.startAuth('antigravity');
    expect(sent.map(({ method }) => method)).toEqual(['POST', 'GET']);
  });

  test('the refusal is shown as a translated message in every locale', () => {
    const hook = readFileSync('src/features/oauth/hooks/useOAuthFlows.ts', 'utf8');
    expect(hook).toContain('isEnterpriseLoginUnsupportedError(err)');
    expect(hook).toContain("t('auth_login.antigravity_enterprise_unsupported')");
    for (const locale of ['en', 'zh-CN', 'zh-TW', 'ru', 'vi', 'ko', 'tr']) {
      const messages = JSON.parse(readFileSync(`src/i18n/locales/${locale}.json`, 'utf8'));
      expect(messages.auth_login.antigravity_enterprise_unsupported?.trim()).toBeTruthy();
    }
  });
});

describe('enterprise credential identification', () => {
  test('the credential listing normalizes auth_mode and identifies enterprise accounts', () => {
    const { files } = normalizeAuthFilesResponse({
      files: [
        { name: 'ent.json', provider: 'antigravity', auth_mode: ` ${ENTERPRISE} ` },
        { name: 'personal.json', provider: 'antigravity' },
        { name: 'codex.json', provider: 'codex', auth_mode: ENTERPRISE },
      ],
    } as unknown as AuthFilesResponse);
    const byName = new Map(files.map((file) => [file.name, file]));
    expect(byName.get('ent.json')?.authMode).toBe(ENTERPRISE);
    expect(byName.get('personal.json')?.authMode).toBeUndefined();
    expect(isAntigravityEnterpriseFile(byName.get('ent.json')!)).toBe(true);
    expect(isAntigravityEnterpriseFile(byName.get('personal.json')!)).toBe(false);
    // auth_mode only means something for Antigravity.
    expect(isAntigravityEnterpriseFile(byName.get('codex.json')!)).toBe(false);
    expect(
      isAntigravityEnterpriseFile({
        name: 'upper.json',
        type: 'antigravity',
        authMode: 'BUSINESS_LICENSED_ENTERPRISE',
      })
    ).toBe(true);
  });
});

describe('enterprise quota', () => {
  const originalRequest = apiCallApi.request;
  const originalSubscription = antigravitySubscriptionApi.get;
  const file = {
    name: 'ent.json',
    provider: 'antigravity',
    authIndex: 'ent-account',
    project_id: PROJECT,
    authMode: ENTERPRISE,
  };
  const groups = [
    {
      displayName: 'Gemini Models',
      buckets: [{ bucketId: 'gemini-weekly', window: 'weekly', remainingFraction: 0.75 }],
    },
  ];
  const licences = {
    licenses: [
      { userTier: 'other-tier', projectId: 'another-project', location: 'us' },
      { userTier: 'enterprise-tier', projectId: PROJECT, location: 'europe' },
    ],
  };
  const mock = (result: Partial<ApiCallResult>, licence: Partial<ApiCallResult> = {}) => {
    const requests: ApiCallRequest[] = [];
    let subscriptionCalls = 0;
    apiCallApi.request = async (request) => {
      requests.push(request);
      const ok = { statusCode: 200, header: {}, bodyText: '', body: null };
      return request.url.endsWith(':fetchLicenses')
        ? { ...ok, body: licences, ...licence }
        : { ...ok, ...result };
    };
    antigravitySubscriptionApi.get = async () => {
      subscriptionCalls += 1;
      return null;
    };
    restorers.push(() => {
      apiCallApi.request = originalRequest;
      antigravitySubscriptionApi.get = originalSubscription;
    });
    return { requests, subscriptionCalls: () => subscriptionCalls };
  };

  test('reads Business AICode for the licensed project and skips consumer endpoints', async () => {
    const { requests, subscriptionCalls } = mock({ body: { groups } });
    const result = await ANTIGRAVITY_CONFIG.fetchQuota(file, t);

    expect(requests.map((request) => request.url)).toEqual([
      'https://businessaicode.googleapis.com/v1beta:fetchLicenses',
      'https://businessaicode.googleapis.com/v1beta/projects/acme-gemini-prod/locations/europe' +
        ':fetchQuotaStatus?entitlement.userTier=enterprise-tier',
    ]);
    for (const request of requests) {
      expect(request.method).toBe('GET');
      expect(request.header?.['X-Goog-User-Project']).toBe(PROJECT);
      expect(request.header?.Authorization).toBe('Bearer $TOKEN$');
      expect(request.data).toBeUndefined();
    }
    expect(subscriptionCalls()).toBe(0);
    expect(result.subscription).toEqual({ plan: 'enterprise', tierName: null, tierId: null });
    expect(result.groups.map((group) => group.label)).toEqual(['Gemini Models']);
    expect(result.groups[0].buckets[0].remainingFraction).toBe(0.75);
  });

  test('accepts groups nested under quotaSummary and an unmetered licence', async () => {
    mock({ bodyText: JSON.stringify({ quotaSummary: { groups } }) });
    expect((await ANTIGRAVITY_CONFIG.fetchQuota(file, t)).groups).toHaveLength(1);

    mock({ body: { overageInfo: { enabled: true } } });
    const unmetered = await ANTIGRAVITY_CONFIG.fetchQuota(file, t);
    expect(unmetered.groups).toEqual([]);
    expect(unmetered.subscription?.plan).toBe('enterprise');
  });

  test('falls back to the first licence and the global location', async () => {
    const { requests } = mock(
      { body: { groups } },
      {
        body: {
          licenses: [{ userTier: 'free-tier' }, { userTier: 'plus-tier', location: '../x' }],
        },
      }
    );
    await ANTIGRAVITY_CONFIG.fetchQuota(file, t);
    expect(requests[1].url).toBe(
      'https://businessaicode.googleapis.com/v1beta/projects/acme-gemini-prod/locations/global' +
        ':fetchQuotaStatus?entitlement.userTier=plus-tier'
    );
  });

  test('surfaces the upstream status when the licence or quota request fails', async () => {
    const denied = { statusCode: 403, bodyText: 'PERMISSION_DENIED' };
    const licenceDenied = mock({ body: { groups } }, denied);
    const licenceError = await ANTIGRAVITY_CONFIG.fetchQuota(file, t).catch((e) => e);
    expect(getStatusFromError(licenceError)).toBe(403);
    expect(licenceDenied.requests).toHaveLength(1);

    mock(denied);
    const quotaError = await ANTIGRAVITY_CONFIG.fetchQuota(file, t).catch((e) => e);
    expect(getStatusFromError(quotaError)).toBe(403);
  });

  test('an account without an enterprise licence is reported, not queried', async () => {
    const { requests } = mock(
      { body: { groups } },
      { body: { licenses: [{ userTier: 'free-tier' }] } }
    );
    const error = await ANTIGRAVITY_CONFIG.fetchQuota(file, t).catch((e) => e);
    expect(error).toBeInstanceOf(Error);
    expect((error as Error).message).toBe('antigravity_quota.enterprise_no_licence');
    expect(requests).toHaveLength(1);
  });

  test('a personal account still uses the consumer quota summary', async () => {
    const { requests } = mock({ body: { groups } });
    await ANTIGRAVITY_CONFIG.fetchQuota({ ...file, authMode: undefined }, t);
    expect(requests[0].method).toBe('POST');
    expect(requests[0].url).toContain('cloudcode-pa');
  });
});

describe('enterprise plan display', () => {
  const classes = bindQuotaClasses(
    Object.fromEntries(QUOTA_CLASS_KEYS.map((key) => [key, key])),
    'test-host'
  );
  const enterprise = { plan: 'enterprise', tierName: null, tierId: null };

  test('the quota card shows an Enterprise plan and an unmetered licence is not an error', () => {
    const quota: AntigravityQuotaState = {
      status: 'success',
      groups: [],
      subscription: enterprise,
    };
    const markup = renderToStaticMarkup(createElement(AntigravityQuotaBody, { quota, classes }));
    expect(markup).toContain(i18n.t('antigravity_subscription.plan_enterprise'));
    expect(markup).toContain(i18n.t('antigravity_quota.enterprise_no_limits'));
    expect(markup).not.toContain(i18n.t('antigravity_quota.empty_models'));
    // Team and business plans use the standard chip, like Codex Business.
    expect(resolveAntigravityCardTier('enterprise')).toBe('standard');
  });

  test('a personal account without buckets keeps the generic empty message', () => {
    const quota: AntigravityQuotaState = { status: 'success', groups: [], subscription: null };
    const markup = renderToStaticMarkup(createElement(AntigravityQuotaBody, { quota, classes }));
    expect(markup).toContain(i18n.t('antigravity_quota.empty_models'));
  });
});

describe('enterprise login UI', () => {
  test('the OAuth page offers an Antigravity Enterprise tile', () => {
    const markup = renderToStaticMarkup(
      createElement(MemoryRouter, null, createElement(OAuthPage))
    );
    expect(markup).toContain(i18n.t('auth_login.antigravity_enterprise_tile'));
    expect(markup).toContain(i18n.t('auth_login.antigravity_enterprise_caption'));
  });

  test('the project dialog labels its field and cannot submit while empty', () => {
    const markup = renderToStaticMarkup(
      createElement(AntigravityEnterpriseDialog, {
        open: true,
        heading: {
          title: 'Antigravity Enterprise sign-in',
          caption: 'Google Cloud project',
          icon: '',
        },
        onSubmit: () => {},
        onClose: () => {},
      })
    );
    expect(markup).toContain(i18n.t('auth_login.antigravity_enterprise_project_label'));
    expect(markup).toContain(i18n.t('auth_login.antigravity_enterprise_description'));
    expect(markup).toMatch(/<button type="submit"[^>]*disabled=""/);
  });

  test('the authorization dialog keeps the enterprise project visible, also after a failure', () => {
    const render = (state: Record<string, unknown>) =>
      renderToStaticMarkup(
        createElement(OAuthFlowDialog, {
          open: true,
          providerId: 'antigravity',
          heading: { title: 'Antigravity OAuth', caption: 'Browser sign-in', icon: '' },
          state,
          text: (suffix: string) => suffix,
          supportsCallback: true,
          onStart: () => {},
          onCancel: () => {},
          onCallbackChange: () => {},
          onCallbackSubmit: () => {},
          onViewAuthFiles: () => {},
          onClose: () => {},
        })
      );
    const label = i18n.t('auth_login.antigravity_enterprise_in_use');
    const waiting = render({
      status: 'waiting',
      url: 'https://a.test',
      enterpriseProject: PROJECT,
    });
    expect(waiting).toContain(label);
    expect(waiting).toContain(PROJECT);
    const failed = render({ status: 'error', error: 'denied', enterpriseProject: PROJECT });
    expect(failed).toContain(label);
    expect(failed).toContain(PROJECT);
    expect(render({ status: 'waiting', url: 'https://a.test' })).not.toContain(label);
  });
});
