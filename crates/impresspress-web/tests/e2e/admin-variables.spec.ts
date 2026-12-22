import { test, expect, type Page } from '@playwright/test';
import { ADMIN_STATE_PATH, loginAsAdmin } from './fixtures/auth';
import { answerConfirm } from './fixtures/confirm';

/**
 * The Variables page's two modals, in a real browser: the Add variable
 * modal's key rule, and editing a variable that has no stored value yet.
 *
 * The server refuses a malformed or unnamespaced variable key with a 400 and a
 * taken one with a 409 (`config_vars::check_variable_key`,
 * `admin::ops::create_variable`). htmx swaps only a 2xx, so the modal's own
 * request gets the form back with the sentence under Key — and these cases
 * prove that lands where a person sees it: under the field, announced, with
 * the field marked invalid, the modal still open, and no toast instead.
 *
 * The edit cases store one override each and remove it again, and the refusals
 * are requests the admin dashboard counts — so this is part of `e2e:writes`,
 * which CI runs on its own server, not the one the visual baselines are
 * taken on.
 */
test.describe('admin variables', () => {
  test.use({ storageState: ADMIN_STATE_PATH });

  async function openAddVariable(page: Page) {
    await loginAsAdmin(page);
    await page.goto('/b/admin/variables', { waitUntil: 'networkidle' });
    await page.locator('[data-action="modal-open"][data-modal-target="create-var"]').click();
    await expect(page.locator('#create-var')).toBeVisible();
  }

  test("the key field's pattern agrees with the server's rule", async ({ page }) => {
    await openAddVariable(page);
    const key = page.locator('#var-key');

    // Mirrors `config_vars::variable_key_tests`: the browser's copy of the
    // rule must reach the same verdict as the server's on both sides of it.
    const valid = [
      'WAFER_RUN_SHARED__APP_NAME',
      'WAFER_RUN_SHARED__AUTH__BOOTSTRAP_ADMIN_PASSWORD',
      'WAFER_RUN__AUTH__JWT_SECRET',
      'IMPRESSPRESS__EMAIL__MAILGUN_API_KEY',
      'MY_ORG__MY_BLOCK__SETTING_2',
      'ACME__S3__2FA_REQUIRED',
      // The runtime accepts an org or block that starts with a digit.
      '3D__VIEWER__X',
      '1ACME__BLOCK__NAME',
    ];
    const invalid = [
      'bad key!',
      'BAD KEY!',
      'IMPRESSPRESS__EMAIL__from',
      'IMPRESSPRESS__EMAIL__FROM-ADDRESS',
      '_ACME__BLOCK__NAME',
      'MY_SETTING',
      'WAFER_RUN_SHARED',
      'IMPRESSPRESS__EMAIL',
      'ACME___BLOCK__NAME',
      'ACME__BLOCK__NAME_',
      'ACME____NAME',
      'WAFER_RUN_SHARED__',
      'IMPRESSPRESS_RUN_MIGRATIONS',
      '__IMPRESSPRESS_RUNTIME_KIND__',
    ];
    for (const [value, mismatch] of [
      ...valid.map((v) => [v, false] as const),
      ...invalid.map((v) => [v, true] as const),
    ]) {
      await key.fill(value);
      expect(
        await key.evaluate((el: HTMLInputElement) => el.validity.patternMismatch),
        value,
      ).toBe(mismatch);
    }
    await expect(key).toHaveAttribute('autocapitalize', 'characters');
    await expect(key).toHaveAttribute('aria-describedby', 'var-key-hint');
    await expect(page.locator('#var-key-hint')).toBeVisible();
  });

  test('a taken key is shown under the Key field, not in a toast', async ({ page }) => {
    await openAddVariable(page);
    const modal = page.locator('#create-var');

    // Seeded on every deployment by `seed_defaults`, so the create is a 409
    // and nothing is written.
    await page.locator('#var-key').fill('WAFER_RUN_SHARED__APP_NAME');
    await page.locator('#var-value').fill('Not saved');
    await modal.getByRole('button', { name: 'Create' }).click();

    const error = page.locator('#var-key-error');
    await expect(error).toHaveText(
      'A variable with the key "WAFER_RUN_SHARED__APP_NAME" already exists. Choose a different key.',
    );
    await expect(error).toHaveAttribute('role', 'alert');
    const key = page.locator('#var-key');
    await expect(key).toHaveAttribute('aria-invalid', 'true');
    await expect(key).toHaveAttribute('aria-describedby', 'var-key-hint var-key-error');
    await expect(key).toHaveValue('WAFER_RUN_SHARED__APP_NAME');
    await expect(key).toBeFocused();
    // Sensitive is on by default, so what was typed is not sent back.
    const value = page.locator('#var-value');
    await expect(value).toHaveValue('');
    await expect(value).toHaveAttribute('type', 'password');
    await expect(page.locator('#var-value-hint')).toContainText('Type it again');
    await expect(modal).toBeVisible();
    await expect(page.locator('#toast-container .toast')).toHaveCount(0);

    // With the key fixed, the browser holds the form back for the value: no
    // request goes out, and the field takes the focus.
    let posts = 0;
    page.on('request', (request) => {
      if (request.method() === 'POST') posts += 1;
    });
    await key.fill('WAFER_RUN_SHARED__E2E_NOT_CREATED');
    await modal.getByRole('button', { name: 'Create' }).click();
    await expect(value).toBeFocused();
    expect(await value.evaluate((el: HTMLInputElement) => el.validity.valueMissing)).toBe(true);
    await expect(modal).toBeVisible();
    expect(posts).toBe(0);
  });

  test("a malformed key that skips the browser's check is refused under the Key field", async ({
    page,
  }) => {
    await openAddVariable(page);
    const modal = page.locator('#create-var');

    // The pattern stops this in the browser; a request that skips it (a
    // stale page, a hand-built post) meets the server's 400 instead, and the
    // modal shows that too.
    await page.locator('#var-key').evaluate((el) => el.removeAttribute('pattern'));
    await page.locator('#var-key').fill('e2e bad key!');
    await modal.getByRole('button', { name: 'Create' }).click();

    const error = page.locator('#var-key-error');
    await expect(error).toContainText('"e2e bad key!" is not a valid variable key');
    await expect(error).toContainText('WAFER_RUN_SHARED__<NAME>');
    await expect(page.locator('#var-key')).toHaveAttribute('aria-invalid', 'true');
    await expect(modal).toBeVisible();
    await expect(page.locator('#toast-container .toast')).toHaveCount(0);

    // The page behind the modal gained no row.
    await modal.getByRole('button', { name: 'Close' }).click();
    await page.goto('/b/admin/variables?tab=all', { waitUntil: 'networkidle' });
    await expect(page.getByText('e2e bad key!', { exact: true })).toHaveCount(0);
  });

  test('a variable with no stored value is set from its row, and put back', async ({ page }) => {
    const key = 'IMPRESSPRESS__LLM__DEFAULT_MODEL';
    await loginAsAdmin(page);
    // From the page that sends an admin here: the link lands on the setting.
    await page.goto('/b/llm/settings', { waitUntil: 'networkidle' });
    await page.getByRole('link', { name: 'Edit in variables' }).click();
    const edit = page.getByRole('button', { name: `Edit ${key}`, exact: true });
    await expect(edit).toBeVisible();
    await expect(page.locator('[data-fold="variable"]:not([hidden])')).toHaveCount(1);
    const row = page.locator('tr').filter({ has: edit });
    await expect(row).toContainText('(not set)');

    const dialog = page.locator('dialog#edit-var');
    await edit.click();
    await expect(dialog).toBeVisible();
    await expect(page.locator('#edit-key')).toHaveValue(key);

    // Blank is refused in the dialog: there is nothing stored to keep.
    await dialog.getByRole('button', { name: 'Save' }).click();
    await expect(page.locator('#edit-value-error')).toBeVisible();
    await expect(page.locator('#edit-value')).toBeFocused();
    await expect(dialog).toBeVisible();
    await expect(page.locator('#toast-container .toast')).toHaveCount(0);

    await page.locator('#edit-value').fill('acme-e2e-model');
    await dialog.getByRole('button', { name: 'Save' }).click();
    await expect(dialog).toBeHidden();
    await expect(row).toContainText('acme-e2e-model');

    await page.getByRole('button', { name: `Remove the stored value of ${key}` }).click();
    await answerConfirm(
      page,
      'Remove value',
      'confirm',
      `Remove the stored value of ${key}? It goes back to its default.`,
    );
    await expect(row).toContainText('(not set)');
  });

  test('a refused value stays in the edit dialog with what was typed', async ({ page }) => {
    await loginAsAdmin(page);
    await page.goto('/b/admin/settings/variables?search=LOGO_URL', { waitUntil: 'networkidle' });
    await page
      .getByRole('button', { name: 'Edit WAFER_RUN_SHARED__LOGO_URL', exact: true })
      .click();
    const dialog = page.locator('dialog#edit-var');
    await page.locator('#edit-value').fill('not-a-url');
    await dialog.getByRole('button', { name: 'Save' }).click();

    await expect(page.locator('#edit-value-error')).toContainText('invalid URL');
    await expect(page.locator('#edit-value')).toHaveValue('not-a-url');
    await expect(page.locator('#edit-value')).toHaveAttribute('aria-invalid', 'true');
    await expect(dialog).toBeVisible();
    await expect(page.locator('#toast-container .toast')).toHaveCount(0);
  });

  test('a shown value cleared with Sensitive ticked is still a clear after the refusal', async ({
    page,
  }) => {
    const key = 'IMPRESSPRESS__EMAIL__MAILGUN_DOMAIN';
    await loginAsAdmin(page);
    await page.goto('/b/admin/settings/variables?search=MAILGUN_DOMAIN', {
      waitUntil: 'networkidle',
    });
    const edit = page.getByRole('button', { name: `Edit ${key}`, exact: true });
    const row = page.locator('tr').filter({ has: edit });
    const dialog = page.locator('dialog#edit-var');
    const value = page.locator('#edit-value');
    const sensitive = dialog.getByRole('checkbox', { name: /^Sensitive/ });
    const save = dialog.getByRole('button', { name: 'Save' });

    await edit.click();
    await value.fill('e2e.example.com');
    await save.click();
    await expect(dialog).toBeHidden();
    await expect(row).toContainText('e2e.example.com');

    await edit.click();
    await expect(value).toHaveValue('e2e.example.com');
    await value.fill('');
    await sensitive.check();
    // Refused as sent, and again when the redrawn form is sent unchanged.
    for (let i = 0; i < 2; i++) {
      const refused = page.waitForResponse((r) => r.request().method() === 'PUT');
      await save.click();
      await refused;
      await expect(page.locator('#edit-value-error')).toContainText('cannot be empty');
      await expect(value).toBeFocused();
      await expect(value).toHaveValue('');
      await expect(sensitive).toBeChecked();
      await expect(dialog).not.toContainText('keep the stored value');
    }

    await sensitive.uncheck();
    await save.click();
    await expect(dialog).toBeHidden();
    await expect(row).toContainText('(not set)');

    await page.getByRole('button', { name: `Remove the stored value of ${key}` }).click();
    await answerConfirm(
      page,
      'Remove value',
      'confirm',
      `Remove the stored value of ${key}? It goes back to its default.`,
    );
    await expect(row).toContainText('(not set)');
  });
});
