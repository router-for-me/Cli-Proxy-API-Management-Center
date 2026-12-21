import { expect, test } from 'bun:test';
import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { I18nextProvider } from 'react-i18next';
import i18n from '@/i18n';
import { LANGUAGE_ORDER } from '@/utils/constants';
import { QuotaHeader } from '@/features/quota/components/QuotaHeader';
import { CooldownAction } from '@/features/quota/components/CooldownAction';

test.each([...LANGUAGE_ORDER])('quota actions keep refresh last in %s', async (lng) => {
  const locale = i18n.cloneInstance({ lng });
  await locale.changeLanguage(lng);
  const markup = renderToStaticMarkup(
    createElement(
      I18nextProvider,
      { i18n: locale },
      createElement(QuotaHeader, {
        totalCount: 2,
        loadedCount: 0,
        attentionCount: 0,
        refreshing: false,
        disableControls: false,
        onRefreshPage: () => {},
        cooldownAction: createElement(CooldownAction, {
          disabled: false,
          busy: false,
          setBusy: () => {},
          reload: async () => {},
        }),
      })
    )
  );
  const recheck = markup.indexOf(locale.t('quota_management.cooldown_update'));
  const refresh = markup.indexOf(locale.t('quota_management.refresh_page_quotas'));
  expect(recheck).toBeGreaterThanOrEqual(0);
  expect(refresh).toBeGreaterThan(recheck);
  expect(markup.slice(refresh)).not.toContain('<button');
});
