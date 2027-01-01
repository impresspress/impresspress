import { execFileSync } from 'node:child_process';
import { readdirSync } from 'node:fs';
import { readFile, writeFile } from 'node:fs/promises';
import { createServer } from 'node:http';
import type { AddressInfo } from 'node:net';
import { fileURLToPath } from 'node:url';
import { test, expect, type Page, type TestInfo } from '@playwright/test';
import { bootServiceWorker, publishedPageTools, runFromConsole } from './fixtures/dev-sandbox';
import { chooseZip, enter, goToPutOnline, replaceTheSite, run } from './fixtures/pages-workspace';
import { execute, structured, waitForTool } from './fixtures/webmcp-helpers';

/**
 * The sandbox with an example site of plain pages, as a newcomer and an agent
 * use it: the bundle `examples/pages-sandbox/build.sh` makes, served on
 * `TEST_PORT` by a plain static host (`playwright.pages.config.ts`).
 *
 * Each test has a browser context of its own, and so a site of its own.
 */

const PAGES = ['/', '/about.html', '/contact.html'];
const HOURS = 'Sunday: 8:00 to 13:00';

/** Every tool of a sandbox of pages, those the page carries out itself included. */
const TOOLS = [
  'dev_delete_file',
  'dev_export',
  'dev_export_manifest',
  'dev_get_generation',
  'dev_list_files',
  'dev_list_generations',
  'dev_read_file',
  'dev_read_reference',
  'dev_rollback',
  'dev_status',
  'dev_write_file',
  'dev_write_files',
  'site_places',
  'site_read_messages',
];

/** The files of the example, from the seed it is built from. */
function exampleFiles(): string[] {
  const site = fileURLToPath(
    new URL('../../../../examples/pages-sandbox/seeds/bakery/site', import.meta.url),
  );
  return readdirSync(site, { recursive: true, withFileTypes: true })
    .filter((entry) => entry.isFile())
    .map((entry) => `${entry.parentPath}/${entry.name}`.slice(site.length + 1));
}

/** Press the button of the download, and give the text of every file in the zip. */
async function downloadSite(page: Page, testInfo: TestInfo): Promise<Record<string, string>> {
  const download = page.waitForEvent('download');
  await page.getByRole('button', { name: 'Download the site' }).click();
  const zip = testInfo.outputPath('site.zip');
  await (await download).saveAs(zip);
  // Python's `zipfile`, as `dev-workspace.spec.ts` reads its export.
  return JSON.parse(
    execFileSync(
      'python3',
      [
        '-c',
        'import json, sys, zipfile\n' +
          'z = zipfile.ZipFile(sys.argv[1])\n' +
          'print(json.dumps({n: z.read(n).decode() for n in z.namelist()}))',
        zip,
      ],
      { encoding: 'utf8' },
    ),
  );
}

/** What pages were not allowed to do, from here on: the part of the policy each time. */
async function recordRefusals(page: Page): Promise<string[]> {
  const refusals: string[] = [];
  await page.exposeFunction('refused', (directive: string) => refusals.push(directive));
  await page.addInitScript(() => {
    document.addEventListener('securitypolicyviolation', (event) => {
      (window as any).refused(event.effectiveDirective);
    });
  });
  return refusals;
}

test('a newcomer sends a message and finds it back', async ({ page }) => {
  test.setTimeout(180_000);
  const refusals = await recordRefusals(page);
  await bootServiceWorker(page);
  await expect(page.getByRole('heading', { level: 1 })).toHaveText('Marigold Lane Bakery');
  await expect(page.getByText('Only in this browser')).toBeVisible();

  await page.getByRole('link', { name: 'Contact', exact: true }).click();
  await page.getByLabel('Your name').fill('Ada');
  await page.getByLabel('Your e-mail address').fill('ada@example.com');
  await page.getByLabel('Your message').fill('A cake for twelve, please.');
  await page.getByRole('button', { name: 'Send message' }).click();
  await expect(page.locator('impresspress-contact-form').getByRole('status')).toHaveText(
    'Thank you. Your message was sent. This site is a draft, so the message stayed in this ' +
      'browser. Open Messages in the bar at the bottom to read it.',
  );
  expect(refusals).toEqual([]);

  await page.getByRole('link', { name: 'Messages', exact: true }).click();
  await page.waitForURL((url) => url.pathname === '/b/dev/messages', { timeout: 60_000 });
  const message = page.locator('#dev-messages li');
  await expect(message).toHaveCount(1);
  for (const part of ['Ada', 'ada@example.com', 'A cake for twelve, please.']) {
    await expect(message).toContainText(part);
  }
});

test('an agent changes the opening hours in the Tool console', async ({ page }) => {
  test.setTimeout(180_000);
  await bootServiceWorker(page);
  await expect(page.locator('main')).toContainText(HOURS);
  await enter(page);
  const { content, sha256 } = await run(page, 'dev_read_file', { path: 'site/index.html' });
  await run(page, 'dev_write_file', {
    path: 'site/index.html',
    content: content.replace(HOURS, 'Sunday: closed'),
    expected_sha256: sha256,
  });
  await page.goto('/');
  await expect(page.locator('main')).toContainText('Sunday: closed');
  await expect(page.locator('main')).not.toContainText(HOURS);
});

test('an agent changes the opening hours through WebMCP', async ({ page }, { project }) => {
  test.skip(project.name !== 'desktop-chrome', 'the same registry whatever the size of the window');
  test.setTimeout(180_000);
  await bootServiceWorker(page);
  await enter(page);
  await waitForTool(page, 'dev_write_file');
  const { content, sha256 } = structured<{ content: string; sha256: string }>(
    await execute(page, 'dev_read_file', { path: 'site/index.html' }),
  );
  structured(
    await execute(page, 'dev_write_file', {
      path: 'site/index.html',
      content: content.replace(HOURS, 'Sunday: closed'),
      expected_sha256: sha256,
    }),
  );
  await page.goto('/');
  await expect(page.locator('main')).toContainText('Sunday: closed');
});

test("the example breaks none of the site's rules", async ({ page }) => {
  test.setTimeout(180_000);
  const refusals = await recordRefusals(page);
  await bootServiceWorker(page);
  for (const path of PAGES) {
    await page.goto(path, { waitUntil: 'networkidle' });
    await expect(page.getByText('Only in this browser')).toBeVisible();
    for (const picture of await page.locator('main img').all()) {
      expect(await picture.evaluate((img: HTMLImageElement) => img.naturalWidth)).toBeGreaterThan(0);
    }
    // A handler written into a tag, such as `onclick`, is held against the
    // policy when something first asks for it.
    await page.evaluate(() => {
      for (const element of document.querySelectorAll('*')) {
        for (const { name } of element.attributes) Reflect.get(element, name);
      }
    });
    // The event of a refusal comes in a task of its own.
    await page.evaluate(() => new Promise((done) => setTimeout(done, 100)));
    expect(refusals, path).toEqual([]);
  }
  // The last of them is the page with the form.
  await expect(page.getByRole('button', { name: 'Send message' })).toBeVisible();
});

test('a page runs no script of its own, loads no picture from elsewhere and sends no form', async ({
  page,
}) => {
  test.setTimeout(180_000);
  const refusals = await recordRefusals(page);
  await bootServiceWorker(page);
  await enter(page);
  await run(page, 'dev_write_file', {
    path: 'site/test.html',
    content: `<!DOCTYPE html><html lang="en"><head><title>As written</title></head><body>
<script>document.title = 'Changed by a script';</script>
<img src="https://example.invalid/picture.png" alt="">
<form action="https://example.invalid/" method="post"><button>Go</button></form>
</body></html>`,
    expected_sha256: null,
  });
  const script = await runFromConsole(page, 'dev_write_file', {
    path: 'site/app.js',
    content: 'document.title = 1;',
    expected_sha256: null,
  });
  expect(script.isError).toBe(true);
  expect(String(script.result)).toContain(
    'A site of pages is made of pages, styles, pictures, fonts and PDF files. site/app.js is ' +
      'not one of those.',
  );

  await page.goto('/test.html');
  await expect.poll(() => refusals).toEqual(expect.arrayContaining(['script-src-elem', 'img-src']));
  await expect(page).toHaveTitle('As written');
  // Last, and in one call: Playwright takes a form that is sent for the start
  // of a navigation, and waits for it before it does anything else.
  const after = await page.evaluate(async () => {
    const refused = new Promise((done) => {
      document.addEventListener('securitypolicyviolation', (event) => done(event.effectiveDirective));
    });
    document.querySelector<HTMLButtonElement>('form button')!.click();
    return [await refused, location.pathname];
  });
  expect(after).toEqual(['form-action', '/test.html']);
});

test('nothing of the sandbox is in the site', async ({ page }, testInfo) => {
  test.setTimeout(180_000);
  await bootServiceWorker(page);
  await expect(page.getByText('Only in this browser')).toBeVisible();
  await enter(page);
  const { content } = await run(page, 'dev_read_file', { path: 'site/index.html' });
  expect(content).toContain('Marigold Lane Bakery');
  expect(content).not.toContain('bar.js');

  await page.goto('/');
  await page.getByRole('link', { name: 'Download', exact: true }).click();
  await page.getByLabel('Keep the contact form').check();
  const files = await downloadSite(page, testInfo);
  expect(Object.keys(files).sort()).toEqual(
    [...exampleFiles(), 'README.txt', 'impresspress-site.json'].sort(),
  );
  expect(files['index.html']).toBe(content);
  expect(files['contact.html']).toContain('</impresspress-contact-form>');
});

test('the download has a mail link in place of the form', async ({ page, hasTouch }, testInfo) => {
  test.setTimeout(180_000);
  await page.setViewportSize({ width: 320, height: 640 });
  await bootServiceWorker(page);
  await page.goto('/');
  await page.getByRole('link', { name: 'Download', exact: true }).click();
  await page.waitForURL((url) => url.pathname === '/b/dev', { timeout: 60_000 });

  const pane = page.locator('#dev-download');
  const status = pane.getByRole('status');
  const button = pane.getByRole('button', { name: 'Download the site' });
  await expect(pane.getByRole('group', { name: 'Your contact form' })).toBeVisible();
  await expect(pane.getByRole('radio', { checked: true })).toHaveCount(0);
  await expect(pane.getByLabel('Keep the contact form')).toHaveAccessibleDescription(
    'For a server of your own with ImpressPress.',
  );
  await button.click();
  await expect(status).toHaveText('Choose what the download has in place of the contact form.');
  await expect(status).toBeInViewport();

  const address = pane.getByLabel('Your e-mail address');
  await expect(address).toBeHidden();
  await pane.getByLabel('A link for e-mail').check();
  await address.fill('hello@bakery');
  await button.click();
  await expect(pane.getByRole('alert')).toHaveText('This is not an e-mail address.');
  await expect(address).toBeFocused();
  for (const control of [button, address, ...(await pane.locator('label.form-radio').all())]) {
    // A mouse needs less than a finger.
    expect((await control.boundingBox())!.height).toBeGreaterThanOrEqual(hasTouch ? 44 : 24);
  }
  expect(
    await page.evaluate(() => {
      const { scrollWidth, clientWidth } = document.documentElement;
      return scrollWidth - clientWidth;
    }),
  ).toBe(0);

  await address.fill('hello@b\u00e4ckerei.example');
  await expect(address).toHaveValue('hello@b\u00e4ckerei.example');
  // Nothing is cut off with text twice as large.
  const larger = await page.addStyleTag({ content: 'html { font-size: 200% !important }' });
  expect(
    await pane.getByRole('group').evaluate((group) => group.scrollWidth - group.clientWidth),
  ).toBe(0);
  await larger.evaluate((style: Element) => style.remove());

  await address.fill('hello@bakery.example');
  const files = await downloadSite(page, testInfo);
  await expect(status).toHaveText('The download has started.');
  await expect(button).toBeFocused();
  const link =
    '<a href="mailto:hello@bakery.example">Send us a message: hello@bakery.example</a>';
  expect(files['contact.html']).toContain(link);
  expect(files['contact.html']).not.toMatch(/impresspress-contact-form|form\.js/);
  expect(files['README.txt']).toContain('The contact form was replaced by a link for e-mail.');

  // What visitors of any web host then see.
  await page.route('https://bakery.example/**', (route) =>
    route.fulfill({ contentType: 'text/html', body: files['contact.html'] }),
  );
  await page.goto('https://bakery.example/contact.html');
  await expect(page.getByRole('link', { name: 'Send us a message' })).toHaveAttribute(
    'href',
    'mailto:hello@bakery.example',
  );
});

test('a download opens again as the same site', async ({ page, hasTouch }, testInfo) => {
  test.setTimeout(180_000);
  await bootServiceWorker(page);
  await enter(page);
  const files = async () =>
    (await run(page, 'dev_list_files', {})).files.map(({ path, sha256 }: any) => [path, sha256]);
  const downloaded = await files();
  await page.getByLabel('Keep the contact form').check();
  await downloadSite(page, testInfo);

  // Another site since: a page changed, one more, and one less.
  const { content, sha256 } = await run(page, 'dev_read_file', { path: 'site/index.html' });
  await run(page, 'dev_write_files', {
    files: [
      {
        path: 'site/index.html',
        content: content.replace(HOURS, 'Sunday: closed'),
        expected_sha256: sha256,
      },
      { path: 'site/news.html', content: '<h1>News</h1>', expected_sha256: null },
    ],
  });
  const about = await run(page, 'dev_read_file', { path: 'site/about.html' });
  await run(page, 'dev_delete_file', { path: 'site/about.html', expected_sha256: about.sha256 });
  expect(await files()).not.toEqual(downloaded);

  await page.getByRole('link', { name: 'Open it here' }).click();
  await expect(page.getByRole('heading', { level: 1 })).toHaveText('Open a site here');
  const zip = testInfo.outputPath('site.zip');
  // Once it is mended, the same file under the same name opens.
  const mended = await readFile(zip);
  await writeFile(zip, 'no zip');
  await page.getByLabel('The zip of the site').setInputFiles(zip);
  await expect(page.getByText('site.zip: This is not a zip.')).toBeVisible();
  await writeFile(zip, mended);
  await chooseZip(page, zip);
  const question = page.getByRole('region', { name: 'Replace the site that is here?' });
  await expect(question).toContainText(`site.zip: ${downloaded.length} files, `);
  // It fits the smallest phone, and a finger finds the buttons.
  await page.setViewportSize({ width: 320, height: 640 });
  expect(
    await page.evaluate(() => {
      const { scrollWidth, clientWidth } = document.documentElement;
      return scrollWidth - clientWidth;
    }),
  ).toBe(0);
  for (const control of await question.locator('button, a').all()) {
    expect((await control.boundingBox())!.height).toBeGreaterThanOrEqual(hasTouch ? 44 : 24);
  }

  // After an answer that stops it, the button has the focus again.
  await page.evaluate(() => {
    const { fetch } = window;
    window.fetch = async () => {
      window.fetch = fetch;
      return new Response('{}', { status: 500 });
    };
  });
  const replaceIt = page.getByRole('button', { name: 'Replace it' });
  await replaceIt.click();
  await expect(page.getByText('That did not work.')).toBeInViewport();
  await expect(replaceIt).toBeFocused();

  await replaceTheSite(page);
  await page.getByRole('link', { name: 'Look at it' }).click();
  await expect(page.getByText(HOURS)).toBeVisible();
  await enter(page);
  expect(await files()).toEqual(downloaded);
  // It is no example any more, and nobody is told to replace its pages.
  await expect(page.getByText('What you can tell your agent')).toHaveCount(0);
  expect((await run(page, 'dev_read_reference', {})).site_markdown).toBeNull();

  // The site that was there is one of the earlier versions.
  const { generations } = await run(page, 'dev_list_generations', {});
  await run(page, 'dev_rollback', { id: generations[1].id });
  await page.goto('/news.html');
  await expect(page.getByRole('heading', { level: 1 })).toHaveText('News');
});

test('put it online shows the places', async ({ page, context, isMobile }) => {
  test.setTimeout(180_000);
  await page.setViewportSize({ width: 320, height: 640 });
  await bootServiceWorker(page);
  await goToPutOnline(page);

  await expect(page.getByText(/^Your site has \d+ files, .* and a contact form\.$/)).toBeVisible();
  // The example has the form, and only one of the places has it too.
  await expect(page.getByRole('heading', { level: 2 })).toHaveText([
    'On a server of your own',
    'At a web host you have',
  ]);
  const firstStep = page.getByRole('heading', { name: '1. Start the program' });
  await expect(page.getByText('You need a computer that runs your site.')).toBeVisible({
    visible: isMobile,
  });
  await expect(firstStep).toBeVisible({ visible: !isMobile });
  if (isMobile) await page.getByText('Steps 1 and 2: on the computer where your site runs').click();
  else {
    // The browser of this project says it runs on Windows.
    await expect(page.locator('pre:visible')).toHaveCount(1);
    await expect(page.locator('pre:visible')).toContainText('.\\impresspress.exe site');
    await context.grantPermissions(['clipboard-read', 'clipboard-write']);
    const copy = page.getByRole('button', { name: 'Copy the lines for Windows', exact: true });
    await copy.click();
    await expect(page.getByText('Copied.')).toBeVisible();
    expect(await page.evaluate(() => navigator.clipboard.readText())).toBe(
      await page.locator('pre:visible').textContent(),
    );
    await page.getByText('Another system').click();
  }
  await expect(firstStep).toBeVisible();
  // The last step is where the site is, on a phone too. The zip is the other way.
  await expect(page.getByRole('heading', { name: '3. Bring your site there' })).toBeVisible();
  await expect(page.getByLabel('The address of your site')).toHaveValue(
    isMobile ? '' : 'http://localhost:8090',
  );
  await page.getByText('Another way: with a zip').click();

  const sticksOut = () =>
    page.evaluate(() => {
      const { scrollWidth, clientWidth } = document.documentElement;
      return scrollWidth - clientWidth;
    });
  expect(await sticksOut()).toBe(0);
  // What goes past a card is cut off, so the page is no wider for it.
  const pastTheirCard = () =>
    page.locator('.dev-place').locator('.btn:visible, pre:visible').evaluateAll((parts) =>
      parts
        .filter((part) => {
          const card = part.closest('.dev-place')!.getBoundingClientRect();
          const { left, right } = part.getBoundingClientRect();
          return left < card.left || right > card.right || part.scrollWidth > part.clientWidth;
        })
        .map((part) => part.textContent),
    );
  expect(await pastTheirCard()).toEqual([]);
  const download = page.getByRole('link', { name: 'Download', exact: true });
  const [words, behind] = await download.evaluate((link) => {
    const { color, backgroundColor } = getComputedStyle(link);
    return [color, backgroundColor];
  });
  expect(words).not.toBe(behind);
  const larger = await page.addStyleTag({ content: 'html { font-size: 200% !important }' });
  expect(await sticksOut()).toBe(0);
  expect(await pastTheirCard()).toEqual([]);
  // There is room left for words, not a column of letters.
  expect((await page.locator('pre:visible').first().boundingBox())!.width).toBeGreaterThan(130);
  await larger.evaluate((style: Element) => style.remove());
  const controls = page.locator('main').locator('.btn:visible, input:visible, summary:visible');
  for (const control of await controls.all()) {
    // A mouse needs less than a finger.
    expect((await control.boundingBox())!.height).toBeGreaterThanOrEqual(isMobile ? 44 : 24);
  }
  await page.setViewportSize({ width: 1280, height: 800 });
  expect(await sticksOut()).toBe(0);

  // After the session has ended, loading it again leads back to it.
  await context.clearCookies();
  await page.reload({ waitUntil: 'commit' });
  await expect(page.getByRole('heading', { level: 1 })).toHaveText('Put it online', {
    timeout: 60_000,
  });
  await download.click();
  await page.waitForURL((url) => url.hash === '#dev-download', { timeout: 60_000 });
});

test('the tools are the tools of a site of pages', async ({ page }) => {
  test.setTimeout(180_000);
  await bootServiceWorker(page);
  await enter(page);
  expect((await publishedPageTools(page)).all).toEqual(TOOLS);
});

test("the pages and the bar fit a phone's width", async ({ page }) => {
  test.setTimeout(180_000);
  await page.setViewportSize({ width: 320, height: 640 });
  await bootServiceWorker(page);
  for (const path of PAGES) {
    await page.goto(path);
    const bar = page.getByRole('navigation', { name: 'This draft' });
    await expect(bar).toBeVisible();
    expect((await bar.boundingBox())!.height, path).toBeLessThanOrEqual(100);
    expect(
      await page.evaluate(() => {
        const { scrollWidth, clientWidth } = document.documentElement;
        return scrollWidth - clientWidth;
      }),
      path,
    ).toBe(0);
  }
});

test('Save says beside the button that it saved', async ({ page }) => {
  test.setTimeout(180_000);
  await bootServiceWorker(page);
  await enter(page);
  await expect(page.locator('#dev-editor-text')).toBeDisabled();
  await page.locator('button[data-path="site/index.html"]').click();
  await expect(page.locator('#dev-editor-title')).toHaveText('site/index.html');
  const text = page.locator('#dev-editor-text');
  await text.fill('<!DOCTYPE html><title>Mine</title>');
  await page.getByRole('button', { name: 'Save' }).click();
  const status = page.locator('#dev-editor').getByRole('status');
  await expect(status).toHaveText('Saved.');
  await expect(status).toBeInViewport();
  await text.pressSequentially('!');
  await expect(status).toHaveText('');

  // What was typed since is not given up without a question.
  await page.locator('button[data-path="site/about.html"]').click();
  const question = page.getByText('What you typed in site/index.html is not saved.');
  await expect(question).toBeVisible();
  await page.keyboard.press('Escape');
  await expect(question).toBeHidden();
  await expect(text).toHaveValue('<!DOCTYPE html><title>Mine</title>!');
  await expect(page.locator('#dev-editor-title')).toHaveText('site/index.html');
});

test('a phone does not zoom into a field', async ({ page, hasTouch }) => {
  test.skip(!hasTouch, 'a finger is what the size is for');
  test.setTimeout(180_000);
  await bootServiceWorker(page);
  await enter(page);
  for (const path of ['/b/dev', '/b/contact/form', '/contact.html']) {
    await page.goto(path);
    if (path === '/b/dev') {
      // The question about the contact form comes later than the page, and its
      // field for an address after this answer.
      await page.getByLabel('A link for e-mail').check();
      await expect(page.locator('#dev-form-address')).toBeVisible();
    }
    // Nobody types into a radio button or a checkbox.
    const fields = page.locator(
      ':is(input:not([type="radio"], [type="checkbox"]), select, textarea):visible:not([tabindex="-1"])',
    );
    await expect(fields.first()).toBeVisible();
    for (const field of await fields.all()) {
      const size = await field.evaluate((element) => parseFloat(getComputedStyle(element).fontSize));
      expect(size, `${path}: ${await field.getAttribute('id')}`).toBeGreaterThanOrEqual(16);
    }
  }
});

/** Prints what a first visit takes. No limit: the number is there to be compared. */
test('the first visit ends on the example', async ({ browser, baseURL }) => {
  test.setTimeout(180_000);
  // In front of the static host, because what a service worker fetches is no
  // request of the page.
  let bytes = 0;
  const counting = createServer(async (request, response) => {
    const answer = await fetch(new URL(request.url!, baseURL));
    const body = Buffer.from(await answer.arrayBuffer());
    bytes += body.length;
    response.writeHead(answer.status, {
      'Content-Type': answer.headers.get('content-type') ?? 'application/octet-stream',
    });
    response.end(body);
  });
  await new Promise<void>((listening) => counting.listen(0, '127.0.0.1', listening));
  const { port } = counting.address() as AddressInfo;
  const context = await browser.newContext({ baseURL: `http://127.0.0.1:${port}` });
  try {
    const page = await context.newPage();
    const started = Date.now();
    await page.goto('/', { waitUntil: 'commit' });
    await expect(page.getByRole('heading', { level: 1 })).toHaveText('Marigold Lane Bakery', {
      timeout: 120_000,
    });
    const took = Date.now() - started;
    console.log(`pages-sandbox: first visit ${took} ms, ${bytes} bytes fetched, not compressed`);
  } finally {
    await context.close();
    counting.close();
  }
});
