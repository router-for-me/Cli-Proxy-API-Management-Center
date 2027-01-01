import { beforeAll, describe, expect, mock, test } from 'bun:test';
import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import i18n from '@/i18n';
import type { AuthFileItem, AuthFileCooldownSnapshot } from '@/types/authFile';
import { AuthFileCooldownSection } from '@/features/authFiles/components/AuthFileCooldownSection';
import {
  buildCooldownProviderCounts,
  collectCooldownEntries,
  countCoolingCredentials,
  filterCooldownEntries,
  getCooldownProviderTabs,
  hasCooldownRecords,
  isResettablyCooling,
  normalizeCooldownProvider,
} from '@/features/cooldowns/logic';
import { QUOTA_CLASS_KEYS } from '@/features/quota/types';
import type { QuotaCardProps } from '@/features/quota/components/QuotaCard';

// Bun does not compile SCSS Modules. Supply the same class contract as Vite.
mock.module('@/features/quota/components/QuotaBody.module.scss', () => ({
  default: Object.fromEntries(QUOTA_CLASS_KEYS.map((key) => [key, key])),
}));
const { QuotaCard } = await import('@/features/quota/components/QuotaCard');
beforeAll(async () => {
  await i18n.changeLanguage('en');
});
const now = Date.now();
const snapshot = (remainingSeconds = 3600, wide = false): AuthFileCooldownSnapshot => ({
  receivedAtMs: now,
  records: [
    {
      scope: wide ? 'credential' : 'model',
      modelKey: wide ? undefined : 'Model-X',
      reason: 'quota',
      retryAt: new Date(now + remainingSeconds * 1000).toISOString(),
      remainingSeconds,
    },
  ],
});
const file: AuthFileItem = {
  name: 'Alpha.json',
  provider: ' CoDeX ',
  authIndex: ' 1 ',
  email: 'Demo@example.test',
  account: 'private-field',
  cooldownSnapshot: snapshot(),
};
const empty = { ...file, cooldownSnapshot: { receivedAtMs: now, records: [] } };
const absent = { name: 'old.json' };
const unknown = { ...empty, cooldownSnapshot: { receivedAtMs: now, records: null } };

describe('cooldown inventory', () => {
  test('distinguishes recorded, resettable, unknown and unsupported states', () => {
    for (const item of [empty, absent, unknown]) {
      expect(hasCooldownRecords(item)).toBe(false);
      expect(isResettablyCooling(item)).toBe(false);
    }
    const unindexed = { ...file, authIndex: '  ' };
    expect(hasCooldownRecords(unindexed)).toBe(true);
    expect(isResettablyCooling(unindexed)).toBe(false);
    expect(isResettablyCooling({ ...file, authIndex: 0 })).toBe(true);
    expect(countCoolingCredentials([file, unindexed, empty, absent, unknown])).toBe(2);
    expect(normalizeCooldownProvider(file)).toBe('codex');
    expect(normalizeCooldownProvider({ ...absent, type: ' Kimi ' })).toBe('kimi');
    expect(normalizeCooldownProvider({ ...absent, provider: ' ' })).toBe('unknown');
  });
  test('active timers sort first by remaining time, scope and name, then elapsed records', () => {
    const entries = collectCooldownEntries(
      [
        empty,
        absent,
        unknown,
        file,
        { ...file, name: 'elapsed', cooldownSnapshot: snapshot(1) },
        { ...file, name: 'beta', cooldownSnapshot: snapshot(12) },
        { ...file, name: 'alpha', cooldownSnapshot: snapshot(12) },
        { ...file, name: 'wide', cooldownSnapshot: snapshot(12, true) },
        { ...file, name: 'soon', cooldownSnapshot: snapshot(5) },
      ],
      now + 1000
    );
    expect(entries.map((entry) => entry.displayName)).toEqual([
      'soon',
      'wide',
      'alpha',
      'beta',
      'Alpha.json',
      'elapsed',
    ]);
    expect(entries[0].summary.earliestSeconds).toBe(4);
    expect(entries[0].authIndex).toBe('1');
    expect(entries.at(-1)?.summary.earliestSeconds).toBe(0);
  });
  test('provider counts, sorted tabs and case-insensitive search respect credential privacy', () => {
    const entries = collectCooldownEntries(
      [
        file,
        {
          ...file,
          name: 'other',
          provider: 'codex',
          email: undefined,
          cooldownSnapshot: snapshot(5, true),
        },
        { name: 'third', type: 'Claude', cooldownSnapshot: snapshot(10, true) },
      ],
      now
    );
    expect(buildCooldownProviderCounts(entries)).toEqual({ all: 3, codex: 2, claude: 1 });
    expect(getCooldownProviderTabs(entries)).toEqual(['all', 'claude', 'codex']);
    expect(getCooldownProviderTabs([])).toEqual(['all']);
    for (const query of [' ALPHA ', 'DEMO@', 'model-X']) {
      expect(filterCooldownEntries(entries, 'codex', query).map((entry) => entry.file)).toEqual([
        file,
      ]);
      expect(filterCooldownEntries(entries, 'claude', query)).toHaveLength(0);
    }
    expect(filterCooldownEntries(entries, 'all', 'CODEX')).toHaveLength(2);
    expect(filterCooldownEntries(entries, 'claude', '')).toHaveLength(1);
    expect(filterCooldownEntries(entries, 'all', 'private-field')).toHaveLength(0);
  });
});

describe('cooldown visibility', () => {
  test('details open only on request', () => {
    const props = { snapshot: file.cooldownSnapshot };
    expect(renderToStaticMarkup(createElement(AuthFileCooldownSection, props))).not.toContain(
      ' open=""'
    );
    expect(
      renderToStaticMarkup(createElement(AuthFileCooldownSection, { ...props, defaultOpen: true }))
    ).toMatch(/<details[^>]* open=""/);
  });
  const card = (item: AuthFileItem, props: Partial<QuotaCardProps> = {}) =>
    renderToStaticMarkup(
      createElement(QuotaCard, {
        entry: { file: item, type: 'codex' },
        resolvedTheme: 'light',
        canRefresh: true,
        resetting: false,
        onRefresh: () => {},
        onReset: () => {},
        onClearCooldown: () => {},
        ...props,
      })
    );
  test('idle, loading, error and fully available quota all retain the clear action', () => {
    const full = card(file, {
      quota: {
        status: 'success',
        windows: [{ id: 'primary', label: '5-hour limit', usedPercent: 0, resetLabel: 'tomorrow' }],
      },
    });
    expect(full).toContain('100%');
    for (const markup of [
      card(file),
      full,
      card(file, { quota: { status: 'loading' } }),
      card(file, { quota: { status: 'error', error: 'unavailable' } }),
    ]) {
      expect(markup).toContain('<details');
      expect(markup).toContain('Clear cooldown');
    }
  });
  test('compact cards show only the badge and no records means no controls', () => {
    const compact = card(file, { glance: true });
    expect(compact).toContain('Local cooldown');
    expect(compact).not.toContain('<details');
    for (const item of [empty, absent, unknown]) {
      expect(card(item)).not.toContain('<details');
      expect(card(item)).not.toContain('Clear cooldown');
      expect(card(item, { glance: true })).not.toContain('Local cooldown');
    }
  });
  test('route and navigation share the sidebar list request', async () => {
    const layout = await Bun.file('src/components/layout/MainLayout.tsx').text();
    const routes = await Bun.file('src/router/MainRoutes.tsx').text();
    expect(routes).toContain("path: '/cooldowns', element: <CooldownsPage />");
    expect(layout).toContain("path: '/cooldowns'");
    expect(layout).toContain("labelKey: 'nav.cooldowns'");
    expect(layout).toContain('countCoolingCredentials(response.files)');
    expect(layout.match(/authFilesApi\.list\(/g)).toHaveLength(1);
  });
});
