import { test, expect, request as playwrightRequest, type Page } from '@playwright/test';
import { ADMIN_STATE_PATH, adminBearer, loginAsAdmin } from './fixtures/auth';
import { visiblePrimaries } from './fixtures/primaries';

/**
 * The legal document editor (`blocks/legalpages/pages.rs`, script in
 * `blocks/legalpages/assets/editor.js`), driven against the live server.
 *
 * It writes — the Terms of Service from a fresh server's empty state, and
 * the Privacy Policy after deleting whatever is stored of it — so it belongs
 * in `e2e:writes`.
 */
test.describe('legal editor', () => {
  test.use({ storageState: ADMIN_STATE_PATH });

  const TERMS = '/b/legalpages/admin/terms';
  const PRIVACY = '/b/legalpages/admin/privacy';

  /** Collect the requests the page sends to the editor's save endpoint. */
  function watchSaves(page: Page): string[] {
    const saves: string[] = [];
    page.on('request', (r) => {
      if (r.method() === 'POST' && r.url().endsWith('/b/legalpages/admin/save')) saves.push(r.url());
    });
    return saves;
  }

  /** Press Ctrl+S and report whether anything prevented the browser's default. */
  async function pressSave(page: Page): Promise<boolean> {
    await page.evaluate(() => {
      (window as unknown as { __savePrevented?: boolean }).__savePrevented = undefined;
      // The window sees the key after every document listener has run. The
      // Control key's own keydown comes first and is not the shortcut.
      const listener = (e: KeyboardEvent) => {
        if (e.key.toLowerCase() !== 's') return;
        (window as unknown as { __savePrevented?: boolean }).__savePrevented = e.defaultPrevented;
        window.removeEventListener('keydown', listener);
      };
      window.addEventListener('keydown', listener);
    });
    await page.keyboard.press('Control+s');
    return page.evaluate(
      () => (window as unknown as { __savePrevented?: boolean }).__savePrevented === true,
    );
  }

  test('write the first version, save it as a draft, publish it, then edit and publish the next', async ({ page }) => {
    await loginAsAdmin(page);
    await page.goto(TERMS, { waitUntil: 'networkidle' });

    const status = page.locator('#document-status .badge');
    const live = page.locator('#live-version');
    const next = page.locator('#next-version');
    const title = page.getByLabel('Title', { exact: true });
    const content = page.getByLabel('Content', { exact: true });
    const editTab = page.getByRole('tab', { name: 'Edit' });
    const previewTab = page.getByRole('tab', { name: 'Preview' });

    // A fresh install has no document: the visitor is told so, and the page
    // offers to write one, titled by its type.
    const visitor = await page.request.get('/b/legalpages/terms');
    expect(await visitor.text()).toContain('This document is not published.');
    await expect(page.getByRole('heading', { level: 2, name: 'Terms of service not published' })).toBeVisible();
    await page.getByRole('button', { name: 'Write the terms of service' }).click();
    await expect(title).toHaveValue('Terms of service');
    await expect(content).toHaveValue('');
    await expect(live).toHaveText('Not published');
    await expect(status).toHaveText('Not saved');

    // Saved, it is a draft, and the page says that nothing is live. The note
    // and the editor fit the screen together.
    await content.fill('## Use\n\nThe first terms.');
    const drafted = page.waitForResponse((r) => r.url().endsWith('/b/legalpages/admin/save'));
    await page.getByRole('button', { name: 'Save draft' }).click();
    expect((await drafted).status()).toBe(200);
    await expect(status).toHaveText('Draft');
    await page.setViewportSize({ width: 1280, height: 900 });
    await page.reload({ waitUntil: 'networkidle' });
    await expect(content).toHaveValue('## Use\n\nThe first terms.');
    const note = page.locator('#unpublished-note');
    await expect(note).toContainText('Nothing is live');
    expect(
      await page.locator('.shell__body').evaluate((body) => body.scrollHeight - body.clientHeight),
    ).toBeLessThanOrEqual(0);

    // The first publish: the number is the server's, the page only says which.
    await expect(next).toHaveText('Publishes as v1');
    const first = page.waitForResponse((r) => r.url().endsWith('/b/legalpages/admin/publish'));
    await page.getByRole('button', { name: 'Publish' }).click();
    expect((await first).status()).toBe(200);
    const liveVersion = 1;
    await expect(live).toHaveText('Live: v1');
    await expect(note).toHaveCount(0);
    await expect(next).toHaveText('Publishes as v2');
    // It is the only document: the editor opens on it.
    await page.reload({ waitUntil: 'networkidle' });
    await expect(status).toHaveText('Published');
    await expect(content).toHaveValue('## Use\n\nThe first terms.');
    await expect(page.locator('input[name="version"]')).toHaveCount(0);

    await title.fill('Terms of Service');
    await content.fill('## Use\n\nThe e2e terms, **in bold**.');

    // Preview: a tab that renders the Markdown into its own panel.
    await previewTab.click();
    await expect(previewTab).toHaveAttribute('aria-selected', 'true');
    await expect(editTab).toHaveAttribute('aria-selected', 'false');
    // The shared `.tabs` strip draws the underline on `.tab.active`, which
    // the script moves with the selection.
    await expect(previewTab).toHaveClass(/\bactive\b/);
    await expect(editTab).not.toHaveClass(/\bactive\b/);
    await expect(page.locator('#editor-edit-pane')).toBeHidden();
    await expect(page.locator('#editor-preview strong')).toHaveText('in bold');

    // Arrow keys move between the tabs and take the focus with them.
    await page.keyboard.press('ArrowLeft');
    await expect(editTab).toBeFocused();
    await expect(editTab).toHaveAttribute('aria-selected', 'true');
    await expect(content).toBeVisible();
    await page.keyboard.press('End');
    await expect(previewTab).toBeFocused();
    await page.keyboard.press('Home');
    await expect(editTab).toBeFocused();

    // Save draft.
    const saved = page.waitForResponse((r) => r.url().endsWith('/b/legalpages/admin/save'));
    await page.getByRole('button', { name: 'Save draft' }).click();
    expect((await saved).status()).toBe(200);
    await expect(status).toHaveText('Draft');

    // The draft is what the editor shows after a reload; the live version is unchanged.
    await page.reload({ waitUntil: 'networkidle' });
    await expect(content).toHaveValue('## Use\n\nThe e2e terms, **in bold**.');
    await expect(status).toHaveText('Draft');
    await expect(live).toHaveText(`Live: v${liveVersion}`);

    // Publish: the draft goes live as the next number, the old live version is archived.
    const chosen = liveVersion + 1;
    const published = page.waitForResponse((r) => r.url().endsWith('/b/legalpages/admin/publish'));
    await page.getByRole('button', { name: 'Publish' }).click();
    const answer = await published;
    expect(answer.status()).toBe(200);
    expect((await answer.json()).version).toBe(chosen);
    await expect(status).toHaveText('Published');
    await expect(live).toHaveText(`Live: v${chosen}`);
    await expect(next).toHaveText(`Publishes as v${chosen + 1}`);

    // Publishing again with nothing changed makes no version, and says so.
    const again = page.waitForResponse((r) => r.url().endsWith('/b/legalpages/admin/publish'));
    await page.getByRole('button', { name: 'Publish' }).click();
    expect((await again).status()).toBe(409);
    await expect(page.locator('.toast-info')).toContainText(
      `Nothing to publish: this text is already live as v${chosen}`,
    );
    await expect(live).toHaveText(`Live: v${chosen}`);

    // Nor does saving it, by the shortcut or the button: the document stays
    // published, now and after a reload.
    for (const save of [
      () => pressSave(page),
      () => page.getByRole('button', { name: 'Save draft' }).click(),
    ]) {
      await page.reload({ waitUntil: 'networkidle' });
      const nothing = page.waitForResponse((r) => r.url().endsWith('/b/legalpages/admin/save'));
      await save();
      expect((await nothing).status()).toBe(200);
      await expect(page.locator('.toast-info')).toContainText(
        `No changes to save: this is the text live as v${chosen}.`,
      );
      await expect(status).toHaveText('Published');
    }
    await page.reload({ waitUntil: 'networkidle' });
    await expect(status).toHaveText('Published');

    // A draft edited back to the live text is removed, and the editor returns
    // to the published version.
    const marker = page.locator('.legal-editor__status').getByText('Unsaved changes');
    await content.fill('## Use\n\nOn second thoughts.');
    await page.getByRole('button', { name: 'Save draft' }).click();
    await expect(status).toHaveText('Draft');
    await content.fill('## Use\n\nThe e2e terms, **in bold**.');
    await expect(marker).toBeVisible();
    await page.getByRole('button', { name: 'Save draft' }).click();
    await expect(page.locator('.toast-info')).toContainText(
      `This is the text already live as v${chosen}, so the draft was removed.`,
    );
    await expect(status).toHaveText('Published');
    await expect(marker).toBeHidden();
    await expect(live).toHaveText(`Live: v${chosen}`);
    await page.reload({ waitUntil: 'networkidle' });
    await expect(status).toHaveText('Published');

    // The public page serves it.
    await page.goto('/b/legalpages/terms', { waitUntil: 'networkidle' });
    await expect(page.locator('.public-page__content')).toContainText('The e2e terms, in bold.');
    await expect(page.locator('.public-page__version')).toHaveText(`v${chosen}`);
  });

  test('a blank title or content is refused at its field, and nothing is published', async ({
    page,
  }) => {
    await loginAsAdmin(page);
    await page.goto(TERMS, { waitUntil: 'networkidle' });
    const title = page.getByLabel('Title', { exact: true });
    const content = page.getByLabel('Content', { exact: true });
    const before = await (await page.request.get('/b/legalpages/terms')).text();

    // Blank content, published from the Preview tab: the editor returns to the
    // tab that holds the field.
    await content.fill('  \n');
    await page.getByRole('tab', { name: 'Preview' }).click();
    await page.getByRole('button', { name: 'Publish' }).click();
    await expect(page.locator('#editor-error')).toHaveText('Enter the content');
    await expect(content).toBeFocused();
    await expect(content).toHaveAttribute('aria-invalid', 'true');
    // Editing the field takes its message away.
    await content.fill('## Use\n\nSomething.');
    await expect(page.locator('#editor-error')).toBeHidden();
    await expect(content).not.toHaveAttribute('aria-invalid', 'true');

    // A title of spaces, saved as a draft.
    await title.fill('   ');
    await page.getByRole('button', { name: 'Save draft' }).click();
    await expect(page.locator('#title-input-error')).toHaveText('Enter a title');
    await expect(title).toBeFocused();

    expect(await (await page.request.get('/b/legalpages/terms')).text()).toBe(before);
  });

  test('unsaved changes are marked, and leaving asks first', async ({ page }) => {
    await loginAsAdmin(page);
    await page.goto(TERMS, { waitUntil: 'networkidle' });
    const content = page.getByLabel('Content', { exact: true });
    const marker = page.locator('.legal-editor__status').getByText('Unsaved changes');
    await expect(marker).toBeHidden();
    await content.fill('## Use\n\nNot saved yet.');
    await expect(marker).toBeVisible();

    // A link unloads the document: the browser asks, and staying keeps the text.
    const asked: string[] = [];
    page.once('dialog', (d) => {
      asked.push(d.type());
      void d.dismiss();
    });
    await page.getByRole('link', { name: 'Privacy', exact: true }).click();
    await expect.poll(() => asked).toEqual(['beforeunload']);
    await expect(page).toHaveURL(new RegExp(`${TERMS}$`));
    await expect(content).toHaveValue('## Use\n\nNot saved yet.');

    // An htmx swap unloads nothing: the page's own dialog asks.
    const swap = () =>
      page.evaluate((url) => {
        (window as unknown as { htmx: { ajax: (...a: unknown[]) => void } }).htmx.ajax('GET', url, {
          target: '#content',
          swap: 'innerHTML',
        });
      }, '/b/legalpages/admin/settings');
    const dialog = page.locator('#confirm-dialog');
    await swap();
    await expect(dialog).toContainText('You have unsaved changes.');
    await dialog.getByRole('button', { name: 'Cancel' }).click();
    await expect(dialog).toBeHidden();
    await expect(content).toHaveValue('## Use\n\nNot saved yet.');

    // Saved: nothing to lose, so nothing asks.
    await page.getByRole('button', { name: 'Save draft' }).click();
    await expect(marker).toBeHidden();
    await swap();
    await expect(page.locator('#legal-editor')).toHaveCount(0);
    await expect(dialog).toBeHidden();

    // Agreeing to discard goes where the reader was going.
    await page.goto(TERMS, { waitUntil: 'networkidle' });
    await content.fill('thrown away');
    await swap();
    await dialog.getByRole('button', { name: 'Discard changes' }).click();
    await expect(page.locator('#legal-editor')).toHaveCount(0);
  });

  test('the public page keeps long text, code and tables inside its card, in the app font', async ({
    page,
  }) => {
    await loginAsAdmin(page);
    await page.goto(TERMS, { waitUntil: 'networkidle' });
    const long = 'x'.repeat(300);
    await page
      .getByLabel('Content', { exact: true })
      .fill(
        `See https://example.com/${long}\n\n\`${long}\`\n\n\`\`\`\n${long}\n\`\`\`\n\n| a | b |\n|---|---|\n| ${long} | c |\n`,
      );
    await page.getByRole('button', { name: 'Publish' }).click();
    await expect(page.locator('#document-status .badge')).toHaveText('Published');

    for (const width of [1440, 390]) {
      await page.setViewportSize({ width, height: 844 });
      await page.goto('/b/legalpages/terms', { waitUntil: 'networkidle' });
      const seen = await page.evaluate(() => {
        const of = (s: string) => document.querySelector<HTMLElement>(s)!;
        const wide = (s: string) => of(s).scrollWidth > of(s).clientWidth;
        const font = (s: string) => getComputedStyle(of(s)).fontFamily;
        return {
          cardClips: wide('.public-page__card'),
          codeScrolls: wide('.public-page__content pre'),
          tableScrolls: wide('.public-page__table'),
          sameFont: font('.public-page__content') === font('.public-page__head h1'),
          font: font('.public-page__content'),
        };
      });
      expect(seen, `${width}px`).toEqual({
        cardClips: false,
        codeScrolls: true,
        tableScrolls: true,
        sameFont: true,
        font: expect.stringMatching(/^system-ui/),
      });
    }
  });

  test('on a long public page, a link at the top edge of the screen gets the click', async ({
    page,
  }) => {
    await loginAsAdmin(page);
    await page.goto(TERMS, { waitUntil: 'networkidle' });
    const clauses = Array.from(
      { length: 60 },
      (_, i) => `[Clause ${i}](/b/legalpages/privacy?clause=${i})\n\n${'Some words. '.repeat(30)}`,
    );
    await page.getByLabel('Content', { exact: true }).fill(clauses.join('\n\n'));
    await page.getByRole('button', { name: 'Publish' }).click();
    await expect(page.locator('#document-status .badge')).toHaveText('Published');

    for (const width of [1200, 390]) {
      await page.setViewportSize({ width, height: 844 });
      await page.goto('/b/legalpages/terms', { waitUntil: 'networkidle' });
      // The way back is there at the top, and the page is one screen after another.
      await expect(page.getByRole('link', { name: 'Go back' })).toBeInViewport();
      const [body, whole] = await page.evaluate(() => [
        Math.round(document.body.getBoundingClientRect().height),
        document.documentElement.scrollHeight,
      ]);
      expect(body).toBe(whole);
      expect(whole).toBeGreaterThan(3 * 844);

      const link = page.getByRole('link', { name: 'Clause 30', exact: true });
      await link.evaluate((a) => a.scrollIntoView({ block: 'start', behavior: 'instant' }));
      const box = (await link.boundingBox())!;
      expect(box.y).toBeLessThan(10);
      await page.mouse.click(box.x + box.width / 2, box.y + box.height / 2);
      await expect(page).toHaveURL(/\/b\/legalpages\/privacy\?clause=30$/);
    }
  });

  test('Ctrl+S saves on the editor and is left alone once the editor is gone', async ({
    page,
  }) => {
    await loginAsAdmin(page);
    const errors: string[] = [];
    page.on('pageerror', (e) => errors.push(e.message));
    const saves = watchSaves(page);
    await page.goto(TERMS, { waitUntil: 'networkidle' });

    // On the editor: the shortcut saves a draft instead of the browser's "Save page".
    await page.getByLabel('Content', { exact: true }).fill('## Use\n\nSaved with the keyboard.');
    const saved = page.waitForResponse((r) => r.url().endsWith('/b/legalpages/admin/save'));
    expect(await pressSave(page)).toBe(true);
    expect((await saved).status()).toBe(200);
    expect(saves).toHaveLength(1);

    // An htmx swap replaces the editor while the document — and the script's
    // listeners — live on.
    await page.evaluate(
      () =>
        new Promise<void>((resolve) => {
          document.body.addEventListener('htmx:afterSettle', () => resolve(), { once: true });
          (window as unknown as { htmx: { ajax: (...a: unknown[]) => void } }).htmx.ajax(
            'GET',
            '/b/legalpages/admin/settings',
            { target: '#content', swap: 'innerHTML' },
          );
        }),
    );
    await expect(page.locator('#legal-editor')).toHaveCount(0);

    // Off the editor, Ctrl+S is the browser's again: not prevented, nothing sent, nothing thrown.
    expect(await pressSave(page)).toBe(false);
    await page.waitForTimeout(300);
    expect(saves).toHaveLength(1);
    expect(errors).toEqual([]);
  });

  test('a document with no version starts from the empty state', async ({ page, baseURL }) => {
    await loginAsAdmin(page);
    const errors: string[] = [];
    page.on('pageerror', (e) => errors.push(e.message));
    const saves = watchSaves(page);

    // Remove every privacy version so the type has no row.
    // A cookie-less context: the bearer login is refused alongside a session
    // cookie that carries no Origin.
    const request = await playwrightRequest.newContext({
      baseURL,
      storageState: { cookies: [], origins: [] },
    });
    const auth = { Authorization: await adminBearer(request) };
    const list = await request.get('/b/legalpages/api/documents?type=privacy', { headers: auth });
    expect(list.status()).toBe(200);
    const { records } = (await list.json()) as {
      records: { id: string; data: { doc_type: string } }[];
    };
    for (const r of records.filter((r) => r.data.doc_type === 'privacy')) {
      const del = await request.delete(`/b/legalpages/api/documents/${r.id}`, { headers: auth });
      expect(del.status()).toBe(200);
    }
    await request.dispose();

    await page.goto(PRIVACY, { waitUntil: 'networkidle' });
    await expect(page.getByRole('heading', { level: 2, name: 'Privacy policy not published' })).toBeVisible();
    await expect(page.locator('#legal-editor')).toBeHidden();
    await expect(page.getByRole('button', { name: 'Save draft' })).toBeHidden();
    await expect(page.getByRole('button', { name: 'Publish' })).toBeHidden();

    // Nothing to save yet: the shortcut stays the browser's.
    expect(await pressSave(page)).toBe(false);
    expect(saves).toHaveLength(0);
    // The empty state's call to action is the page's one primary; the
    // header's Publish waits, hidden, for the editor.
    await expect(visiblePrimaries(page)).resolves.toEqual({ page: ['Write the privacy policy'], dialogs: [] });

    await page.getByRole('button', { name: 'Write the privacy policy' }).click();
    // The script swaps them: the editor's Publish is now the one primary.
    await expect(visiblePrimaries(page)).resolves.toEqual({ page: ['Publish'], dialogs: [] });
    await expect(page.getByLabel('Title', { exact: true })).toBeFocused();
    await expect(page.getByLabel('Title', { exact: true })).toHaveValue('Privacy policy');
    await expect(page.locator('#next-version')).toHaveText('Publishes as v1');
    await expect(page.locator('#legal-editor-empty')).toBeHidden();

    // Publishing the first version puts the type back as it was.
    await page.getByLabel('Content', { exact: true }).fill('## Data\n\nWe keep what we need.');
    const published = page.waitForResponse((r) => r.url().endsWith('/b/legalpages/admin/publish'));
    await page.getByRole('button', { name: 'Publish' }).click();
    expect((await published).status()).toBe(200);
    await expect(page.locator('#live-version')).toHaveText('Live: v1');
    await expect(page.locator('#document-status .badge')).toHaveText('Published');
    expect(errors).toEqual([]);
  });
});
