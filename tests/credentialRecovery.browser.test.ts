import { expect, test } from 'bun:test';

const origin = process.env.SYSTEM_TEST_ORIGIN;
const playwright = process.env.SYSTEM_TEST_PLAYWRIGHT;

test.skipIf(!origin || !playwright)(
  'targeted sign-in: prompt only when required, starts on open, state-bound callback',
  async () => {
    const { chromium } = await import(playwright!);
    const browser = await chromium.launch({ channel: 'chrome' });
    try {
      const page = await browser.newPage({ locale: 'en-US', reducedMotion: 'reduce' });
      const target = { name: 'fixture.json', auth_index: '7' };
      const signInRequired = {
        type: 'codex',
        recovery_stage: 'sign_in_required',
        renewal_state: 'sign_in_required',
        next_action: 'sign_in',
        requires_sign_in: true,
      };
      const file = { ...target, ...signInRequired, status_message: 'Fixture token revoked' };
      const second = { name: 'second.json', auth_index: '8', ...signInRequired };
      // v8 reports a stage for healthy credentials too; they must not be prompted.
      const healthy = {
        name: 'healthy.json',
        auth_index: '9',
        type: 'codex',
        recovery_stage: 'loaded',
        renewal_state: 'awaiting_first_renewal',
        requires_sign_in: false,
      };
      const posts: Array<[string, unknown]> = [];
      let callback = false;
      let holdStart = false;
      let releaseStart: () => void = () => {};
      let managementRefusal = false;
      await page.route(
        '**/v8/management/**',
        async (route: {
          request(): { url(): string; method(): string; postDataJSON(): unknown };
          fulfill(reply: object): Promise<void>;
        }) => {
          const req = route.request();
          const path = new URL(req.url()).pathname.replace('/v8/management', '');
          if (req.method() === 'POST') posts.push([path, req.postDataJSON()]);
          if (path === '/oauth/auth-url' && holdStart) {
            await new Promise<void>((resolve) => {
              releaseStart = resolve;
            });
            return route.fulfill({
              json: { state: 'late-state', url: 'https://example.invalid/late' },
            });
          }
          if (path === '/oauth/status' && managementRefusal) {
            return route.fulfill({ status: 401, json: { error: 'invalid management key' } });
          }
          if (path === '/oauth/callback') callback = true;
          const json =
            path === '/credentials'
              ? { files: [file, second, healthy] }
              : path === '/oauth/auth-url'
                ? { state: 'test-state', url: 'https://example.invalid/authorize' }
                : path === '/oauth/status'
                  ? callback
                    ? {
                        status: 'ok',
                        saved: true,
                        adopted: false,
                        adoption_error: 'Fixture adoption pending',
                      }
                    : { status: 'wait' }
                  : {};
          return route.fulfill({ json });
        }
      );
      await page.goto(`${origin}/#/auth-files`);
      await page.locator('input[type=password]').fill('fixture-only');
      await page.getByRole('button', { name: 'Login', exact: true }).click();

      const signInButtons = page.getByRole('button', { name: 'Sign in again', exact: true });
      await signInButtons.first().waitFor();
      expect(await signInButtons.count()).toBe(2);
      // The reason lives in the prompt's tip, not in a visible strip.
      expect(await page.getByText('Fixture token revoked', { exact: true }).isVisible()).toBe(
        false
      );
      expect(posts).toEqual([]);

      // Opening the dialog is the intent: the targeted session starts without another click.
      await signInButtons.first().click();
      const dialog = page.getByRole('dialog');
      await dialog.getByRole('link').waitFor();
      expect(posts).toEqual([['/oauth/auth-url', { ...target, is_webui: true }]]);

      const callbackInput = dialog.getByRole('textbox', { name: 'Callback URL' });
      await callbackInput.fill('http://localhost/callback?state=other&code=fixture');
      await dialog.getByRole('button', { name: 'Submit', exact: true }).click();
      await dialog.getByText('Paste the callback URL from this sign-in attempt.').waitFor();
      expect(posts).toHaveLength(1);

      const url = 'http://localhost/callback?state=test-state&code=fixture';
      await callbackInput.fill(url);
      await dialog.getByRole('button', { name: 'Submit', exact: true }).click();
      // Saved but not loaded by the proxy is reported as a failure, with a way to retry.
      await dialog.getByText('Fixture adoption pending').waitFor();
      expect(posts.at(-1)).toEqual(['/oauth/callback', { redirect_url: url }]);
      callback = false;

      // A retry whose start is still in flight when the dialog closes is cancelled on
      // arrival and never shows up in the next credential's dialog.
      holdStart = true;
      const pending = page.waitForRequest('**/oauth/auth-url');
      await dialog.getByRole('button', { name: 'Start over', exact: true }).click();
      await pending;
      await page.keyboard.press('Escape');
      await dialog.waitFor({ state: 'detached' });
      holdStart = false;
      await signInButtons.last().click();
      await dialog.getByText(/second.json/).waitFor();
      const cancelled = page.waitForRequest(
        (req: { url(): string; method(): string }) =>
          req.method() === 'DELETE' && req.url().endsWith('/oauth/session?state=late-state')
      );
      releaseStart();
      await cancelled;
      expect(await dialog.locator('a[href*="/late"]').count()).toBe(0);
      expect(posts.at(-1)).toEqual([
        '/oauth/auth-url',
        { name: 'second.json', auth_index: '8', is_webui: true },
      ]);

      managementRefusal = true;
      await page.waitForURL('**/#/login');
    } finally {
      await browser.close();
    }
  },
  45_000
);
