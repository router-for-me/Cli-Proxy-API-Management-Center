import { afterAll, afterEach, describe, expect, mock, spyOn, test } from 'bun:test';
import { existsSync, readFileSync } from 'node:fs';
import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import i18n from '../src/i18n/index';
import { authFilesApi } from '../src/services/api/authFiles';
import { apiClient } from '../src/services/api/client';
import { buildRoutingBoard, routingApi } from '../src/services/api/routing';
import {
  buildRoutingPlan,
  draftFromBoard,
  moveMember,
  resolveRoute,
} from '../src/features/routing/logic';
import { TierLadder } from '../src/features/routing/components/TierLadder';
import { PolicyPanel } from '../src/features/routing/components/PolicyPanel';
import type { AuthFileItem } from '../src/types/authFile';

test('language changes do not trigger board reloads or reset the draft', () => {
  const source = readFileSync('src/features/routing/RoutingPage.tsx', 'utf8');
  const load = source.slice(
    source.indexOf('  const load = useCallback'),
    source.indexOf('  useEffect(() => {')
  );
  expect(load).toContain('[connected, fetchConfig, loadModels]');
  expect(load).not.toContain("t('common.unknown_error')");
  expect(source).toContain("message: error || t('common.unknown_error')");
});

const RAW = {
  routing: { strategy: 'round-robin' },
  'api-keys': {
    codex: [{ name: 'opencode', priority: 20, keys: [{ 'api-key': 'sk-codex-aaaa' }] }],
    claude: [
      { name: 'claude-off', keys: [{ 'api-key': 'sk-claude-bbbb', 'excluded-models': ['*'] }] },
    ],
  },
};
const FILES: AuthFileItem[] = [
  { name: 'main.json', type: 'codex', email: 'main@example.com', priority: 0 },
  { name: 'runtime', type: 'gemini', runtimeOnly: true },
];

/** One card's markup: from its key to the next card. */
const cardMarkup = (html: string, key: string): string => {
  const rest = html.slice(html.indexOf(`data-member-key="${key}"`));
  const next = rest.indexOf('data-member-key=', 1);
  return next < 0 ? rest : rest.slice(0, next);
};

const restores: Array<{ mockRestore: () => void }> = [];
afterEach(() => {
  restores.splice(0).forEach((spy) => spy.mockRestore());
});

// i18n is a process-wide singleton shared with other test files.
const initialLanguage = i18n.language;
afterAll(async () => {
  await i18n.changeLanguage(initialLanguage);
});

describe('routing board rendering', () => {
  test('renders tiers on a rail with drop gaps, states and accessible controls', async () => {
    await i18n.changeLanguage('zh-CN');
    const board = buildRoutingBoard(RAW, FILES);
    const draft = draftFromBoard(board);
    const html = renderToStaticMarkup(
      createElement(TierLadder, {
        members: new Map(board.members.map((member) => [member.key, member])),
        draft,
        preview: resolveRoute(board, draft, { channels: {}, credentials: {} }, null, 0),
        priorities: {
          'key:codex:0:0': 20,
          'key:claude:0:0': 0,
          'cred:main.json': 0,
          'cred:runtime': 0,
        },
        model: null,
        nowMs: 0,
        theme: 'light',
        entryControl: null,
        onMove: () => {},
        onStep: () => {},
        onEditWeights: () => {},
      })
    );
    expect(html).toContain('请求进入');
    expect(html).toContain('首选');
    expect(html).toContain('备用 1');
    expect(html).toContain('正在承接请求');
    expect(html).toContain('整层不可用时转入下一层');
    expect(html).toContain('main@example.com');
    expect(html).toContain('aria-haspopup="menu"');
    // Runtime-only credentials show a lock instead of a drag handle and are not draggable.
    expect(html).toMatch(/draggable="false"[^>]*data-member-key="cred:runtime"/);
    expect(html).not.toContain('sk-codex-aaaa');
  });

  test('API keys show their configured disabled state; only enabled ones note missing cooldowns', async () => {
    await i18n.changeLanguage('zh-CN');
    const board = buildRoutingBoard(RAW, FILES);
    const draft = draftFromBoard(board);
    const html = renderToStaticMarkup(
      createElement(TierLadder, {
        members: new Map(board.members.map((member) => [member.key, member])),
        draft,
        preview: resolveRoute(board, draft, { channels: {}, credentials: {} }, null, 0),
        priorities: {},
        model: null,
        nowMs: 0,
        theme: 'light',
        entryControl: null,
        onMove: () => {},
        onStep: () => {},
        onEditWeights: () => {},
      })
    );
    // CSS Modules are not compiled under bun:test; the route state drives the dimmed style.
    const cardState = (key: string) =>
      html.match(new RegExp(`data-member-key="${key}" data-state="([^"]*)"`))?.[1] ?? '';

    // Disabled in configuration: reliable, so marked and dimmed, with no cooldown note.
    const disabledKey = cardMarkup(html, 'key:claude:0:0');
    expect(disabledKey).toContain('已停用');
    expect(disabledKey).not.toContain('无冷却信息');
    expect(cardState('key:claude:0:0')).toBe('disabled');

    // Enabled API key: normal; the missing-runtime-state note lives in its tooltip, not inline.
    const enabledKey = cardMarkup(html, 'key:codex:0:0');
    const cardTitle = (key: string) =>
      html.match(new RegExp(`title="([^"]*)" data-member-key="${key}"`))?.[1] ?? '';
    expect(cardTitle('key:codex:0:0')).toContain('无冷却信息');
    expect(enabledKey).not.toContain('无冷却信息');
    expect(cardTitle('key:claude:0:0')).not.toContain('无冷却信息');
    expect(enabledKey).not.toContain('已停用');
    expect(cardState('key:codex:0:0')).toBe('serving');

    // Credentials report real runtime state and never carry the note.
    expect(cardMarkup(html, 'cred:main.json')).not.toContain('无冷却信息');
    const card = readFileSync('src/features/routing/components/MemberCard.tsx', 'utf8');
    expect(card).toContain("const muted = state === 'disabled' || state === 'ineligible';");
  });

  test('the strategy picker is a keyboard radio group', async () => {
    await i18n.changeLanguage('en');
    const html = renderToStaticMarkup(
      createElement(PolicyPanel, {
        settings: {
          strategy: 'weighted-round-robin',
          sessionAffinity: false,
          requestRetry: 3,
          maxRetryCredentials: 0,
        },
        onChange: () => {},
      })
    );
    expect(html).toContain('role="radiogroup"');
    expect(html).toMatch(/role="radio" aria-checked="true" tabindex="0"[^>]*>.*Weighted/);
    // De-slop: the strategy names speak for themselves; no per-strategy explanation.
    expect(html).not.toContain('Requests are split across the tier by weight.');
  });

  test('styles respect reduced motion and the route is registered behind navigation', () => {
    const page = readFileSync('src/features/routing/RoutingPage.module.scss', 'utf8');
    const card = readFileSync('src/features/routing/components/MemberCard.module.scss', 'utf8');
    const bar = readFileSync('src/features/config/components/FloatingSaveBar.module.scss', 'utf8');
    expect(page).toContain('@media (prefers-reduced-motion: reduce)');
    expect(card).toContain('@media (prefers-reduced-motion: reduce)');
    expect(bar).toContain('@media (prefers-reduced-motion: reduce)');
    expect(readFileSync('src/router/MainRoutes.tsx', 'utf8')).toContain(
      "{ path: '/routing', element: <RoutingPage /> }"
    );
    expect(readFileSync('src/components/layout/MainLayout.tsx', 'utf8')).toContain(
      "labelKey: 'nav.routing'"
    );
  });
});

describe('routing save bar', () => {
  test('reuses Config’s floating save bar component instead of a styled copy', () => {
    const bar = readFileSync('src/features/routing/components/RoutingSaveBar.tsx', 'utf8');
    const shared = readFileSync('src/features/config/components/FloatingSaveBar.tsx', 'utf8');
    const styles = readFileSync(
      'src/features/config/components/FloatingSaveBar.module.scss',
      'utf8'
    );
    const page = readFileSync('src/features/routing/RoutingPage.tsx', 'utf8');
    expect(bar).toContain("from '@/features/config/components/FloatingSaveBar'");
    expect(bar).toContain('heightVar="--routing-action-bar-height"');
    expect(bar).not.toContain('.module.scss');
    expect(existsSync('src/features/routing/components/RoutingSaveBar.module.scss')).toBe(false);
    // Portalled: sticky/fixed inside the page-transition layer does not track the viewport.
    expect(shared).toContain('createPortal(');
    expect(shared).toContain('if (!visible');
    expect(shared).toContain('useActionBarHeightVar(containerRef, heightVar, visible)');
    expect(styles).toContain('left: var(--content-center-x, 50%)');
    expect(styles).toContain('border-radius: $radius-lg');
    expect(styles).toContain('-webkit-backdrop-filter: blur(12px)');
    // Review-before-save stays: the bar's save opens the change review dialog.
    expect(page).toContain('onSave={() => setReviewOpen(true)}');
    // A page sliding out must not leave its bar behind.
    expect(page).toContain('visible={isCurrentLayer && !loading && dirty}');
  });
});

describe('applying a routing plan', () => {
  const planFor = () => {
    const board = buildRoutingBoard(RAW, FILES);
    const draft = draftFromBoard(board);
    draft.tiers = moveMember(draft.tiers, 'cred:main.json', { kind: 'gap', index: 0 });
    // Joining the runtime-only credential's tier takes its fixed priority.
    draft.tiers = moveMember(draft.tiers, 'key:codex:0:0', { kind: 'tier', tierId: 'p0' });
    draft.settings = { ...draft.settings, sessionAffinity: true };
    return { board, plan: buildRoutingPlan(board, draft) };
  };

  const capturedClient = () => {
    const client = apiClient.captureConnection();
    restores.push(spyOn(apiClient, 'captureConnection').mockReturnValue(client));
    return client;
  };

  test('writes credentials first, then the configuration once against a fresh read', async () => {
    const client = capturedClient();
    const calls: string[] = [];
    const patchFields = mock(async (name: string) => {
      calls.push(`fields:${name}`);
      return {};
    });
    restores.push(spyOn(authFilesApi, 'patchFields').mockImplementation(patchFields));
    restores.push(
      spyOn(client, 'getRaw').mockImplementation((async (url: string) => {
        calls.push(`get:${url}`);
        return { data: RAW, headers: { etag: '"fresh"' } };
      }) as typeof client.getRaw)
    );
    const patch = mock(async (url: string, body: unknown) => {
      calls.push(`patch:${url}`);
      return body;
    });
    restores.push(spyOn(client, 'patch').mockImplementation(patch as typeof client.patch));

    const { board, plan } = planFor();
    const result = await routingApi.applyPlan(board, plan);

    expect(calls).toEqual(['fields:main.json', 'get:/config', 'patch:/config']);
    expect(result.failed).toBeNull();
    expect(result.applied).toEqual(['cred:main.json', 'key:codex:0:0', 'settings']);
    const body = patch.mock.calls[0][1] as Record<string, any>; // eslint-disable-line @typescript-eslint/no-explicit-any
    expect(patch).toHaveBeenCalledWith('/config', body, { headers: { 'If-Match': '"fresh"' } });
    expect(body.routing).toEqual({ 'session-affinity': true });
    expect(plan.priorities).toEqual({ 'cred:main.json': 10, 'key:codex:0:0': 0 });
    expect(body['api-keys'].codex[0].keys[0].priority).toBe(0);
  });

  for (const etag of [undefined, '"stale"']) {
    test(`keeps applied credentials when config ETag is ${etag ?? 'missing'}`, async () => {
      const client = capturedClient();
      restores.push(spyOn(authFilesApi, 'patchFields').mockResolvedValue({}));
      restores.push(
        spyOn(client, 'getRaw').mockImplementation((async () => ({
          data: RAW,
          headers: { etag },
        })) as typeof client.getRaw)
      );
      const preconditionFailed = Object.assign(new Error('Precondition failed'), { status: 412 });
      const patch = spyOn(client, 'patch').mockRejectedValue(preconditionFailed);
      restores.push(patch);
      const { board, plan } = planFor();
      const result = await routingApi.applyPlan(board, plan);
      expect(result.applied).toEqual(['cred:main.json']);
      expect(result.failed?.key).toBe('config');
      expect(result.notAttempted).toEqual(['key:codex:0:0', 'settings']);
      if (etag) {
        expect(patch).toHaveBeenCalledTimes(1);
        expect(patch.mock.calls[0][2]).toEqual({ headers: { 'If-Match': etag } });
        expect(result.failed?.error).toBe(preconditionFailed);
      } else {
        expect(patch).not.toHaveBeenCalled();
      }
    });
  }

  test('stops at the first failed credential and reports what was not attempted', async () => {
    restores.push(
      spyOn(authFilesApi, 'patchFields').mockImplementation(async () => {
        throw new Error('boom');
      })
    );
    const patch = spyOn(apiClient, 'patch');
    restores.push(patch);

    const { board, plan } = planFor();
    const result = await routingApi.applyPlan(board, plan);

    expect(result.failed?.key).toBe('cred:main.json');
    expect(result.applied).toEqual([]);
    expect(result.notAttempted).toEqual(['key:codex:0:0', 'settings']);
    expect(patch).not.toHaveBeenCalled();
  });
});
