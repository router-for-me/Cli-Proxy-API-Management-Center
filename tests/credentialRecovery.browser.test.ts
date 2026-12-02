import { expect, test } from 'bun:test';

const origin = process.env.SYSTEM_TEST_ORIGIN;
const playwright = process.env.SYSTEM_TEST_PLAYWRIGHT;

test.skipIf(!origin || !playwright)(
  'targeted recovery: explicit inference, opt-in model and state-bound callback',
  async () => {
    const { chromium } = await import(playwright!);
    const browser = await chromium.launch({ channel: 'chrome' });
    try {
      const page = await browser.newPage({ locale: 'en-US', reducedMotion: 'reduce' });
      const target = { name: 'fixture.json', auth_index: '7' };
      const file = {
        ...target,
        type: 'codex',
        recovery_stage: 'sign_in_required',
        next_action: 'sign_in',
        inference_verified: false,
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
          if (path === '/credentials/verify' && managementRefusal) {
            return route.fulfill({ status: 401, json: { error: 'invalid management key' } });
          }
          if (path === '/credentials/verify')
            return route.fulfill({
              status: 401,
              json: {
                status: 'error',
                verified: false,
                error: 'Fixture upstream refusal',
                credential: file,
              },
            });
          if (path === '/oauth/callback') callback = true;
          const json =
            path === '/credentials'
              ? { files: [file, { ...file, name: 'second.json', auth_index: '8' }] }
              : path === '/oauth/auth-url'
                ? { state: 'test-state', url: 'https://example.invalid/authorize' }
                : path === '/oauth/status'
                  ? callback
                    ? {
                        status: 'ok',
                        saved: true,
                        adopted: false,
                        recovery_stage: 'credential_saved',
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
      const recoveryButtons = page.getByRole('button', { name: /Credential recovery/ });
      await recoveryButtons.first().click();
      const dialog = page.getByRole('dialog');
      await dialog.getByText('Next action').waitFor();
      expect(posts).toEqual([]);
      await dialog.getByRole('button', { name: 'Verify this credential with inference' }).click();
      await dialog.getByText('Fixture upstream refusal').waitFor();
      expect(posts).toEqual([['/credentials/verify', target]]);
      await dialog.getByLabel('Verification model (optional)').fill(' example-model ');
      await dialog.getByRole('checkbox').check();
      await dialog.getByRole('button', { name: 'Sign in again' }).click();
      await dialog
        .getByLabel('Callback URL')
        .fill('http://localhost/callback?state=other&code=fixture');
      await dialog.getByRole('button', { name: 'Submit Callback URL' }).click();
      await dialog.getByText('Paste the callback URL from this sign-in attempt.').waitFor();
      expect(posts.slice(1)).toEqual([
        [
          '/oauth/auth-url',
          { ...target, is_webui: true, verify: true, verify_model: 'example-model' },
        ],
      ]);
      const url = 'http://localhost/callback?state=test-state&code=fixture';
      await dialog.getByLabel('Callback URL').fill(url);
      await dialog.getByRole('button', { name: 'Submit Callback URL' }).click();
      await dialog.getByText('Fixture adoption pending').waitFor();
      expect(posts.at(-1)).toEqual(['/oauth/callback', { redirect_url: url }]);

      // The first dialog closes while start is in flight. Its returned state is
      // cleaned up rather than starting a poll or appearing on the second target.
      holdStart = true;
      const pending = page.waitForRequest('**/oauth/auth-url');
      await dialog.getByRole('button', { name: 'Sign in again' }).click();
      await pending;
      await page.keyboard.press('Escape');
      await dialog.waitFor({ state: 'detached' });
      await recoveryButtons.last().click();
      await dialog.getByText(/second.json/).waitFor();
      const cancelled = page.waitForRequest(
        (req: { url(): string; method(): string }) =>
          req.method() === 'DELETE' && req.url().endsWith('/oauth/session?state=late-state')
      );
      releaseStart();
      await cancelled;
      expect(await dialog.getByRole('link').count()).toBe(0);
      managementRefusal = true;
      await dialog.getByRole('button', { name: 'Verify this credential with inference' }).click();
      await page.waitForURL('**/#/login');
    } finally {
      await browser.close();
    }
  },
  45_000
);
