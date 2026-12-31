import { readdirSync, readFileSync } from 'node:fs';
import { createServer } from 'node:http';
import type { AddressInfo } from 'node:net';
import { join, relative } from 'node:path';
import { fileURLToPath } from 'node:url';
import type { Page, Request } from '@playwright/test';
import type { HandedOver } from './fixtures/hand-over';
import {
  button,
  expect,
  heading,
  isFitForAPhone,
  openSandbox,
  publish,
  putOnline,
  send,
  siteFor,
  status,
  testWithSandbox as test,
} from './fixtures/owner-page';

/**
 * New pages as their owner sees them before they are online: in a frame that
 * loads and runs nothing, with every address they lead to
 * (`playwright.site.config.ts`).
 */

const BAKERY = fileURLToPath(
  new URL('../../../../examples/pages-sandbox/seeds/bakery/site', import.meta.url),
);
const bakery = (): HandedOver[] =>
  readdirSync(BAKERY, { recursive: true, withFileTypes: true })
    .filter((it) => it.isFile())
    .map((it) => join(it.parentPath, it.name))
    .map((file) => ({ path: relative(BAKERY, file), text: readFileSync(file, 'utf8') }));

const PIXEL = Buffer.from(
  'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==',
  'base64',
);
const html = (body: string, head = '') =>
  `<!doctype html><html lang="en"><head><title>A page</title>${head}</head><body>${body}</body></html>`;

/** Another site, which counts who comes to it, and has one page: `page`. */
async function elsewhere() {
  const seen: string[] = [];
  let connections = 0;
  let page = '';
  const server = createServer((request, response) => {
    // A program of the computer can look what listens here. It is no browser.
    if (!request.headers['user-agent']?.startsWith('Mozilla/')) {
      connections -= 1;
      return response.writeHead(200, { Connection: 'close' }).end();
    }
    seen.push(request.url ?? '');
    response.writeHead(200, { 'Content-Type': 'text/html; charset=utf-8' }).end(page);
    page = '';
  });
  server.on('connection', () => (connections += 1));
  await new Promise<void>((resolve) => server.listen(0, 'localhost', resolve));
  return {
    address: `http://localhost:${(server.address() as AddressInfo).port}`,
    seen,
    connections: () => connections,
    has: (text: string) => (page = text),
    close: () => {
      server.closeAllConnections();
      return new Promise((resolve) => server.close(resolve));
    },
  };
}

const frame = (tab: Page) => tab.frameLocator('iframe');
const leads = (tab: Page) => tab.locator('[data-list=leads] li');
const saysOfLeads = (tab: Page) => tab.locator('[data-leads-say]');
const NOTHING_NEW = 'Nothing in these pages leads to a new address.';

async function isShown(tab: Page) {
  await expect(heading(tab)).toHaveText('New pages for your site');
  await expect(saysOfLeads(tab)).not.toHaveText(/^(Looking.*)?$/);
}

/** What the page's own script `name` makes of something, in this browser. */
async function inPage<Asked, Made>(
  page: Page,
  address: string,
  name: string,
  asked: Asked,
  // Runs in the page.
  make: (module: any, asked: Asked) => Made,
): Promise<Made> {
  await page.goto(`${address}/b/site`);
  const module = await page.evaluateHandle((at) => import(at), `/b/site/assets/${name}`);
  return (await module.evaluate(make as any, asked)) as Made;
}

test('the bakery is seen as it will look, and then published', async ({
  page,
  site,
  sandbox,
  browserName,
}) => {
  await siteFor(page, site, sandbox);
  await openSandbox(page, site, sandbox, null, bakery());
  const tab = await putOnline(page);
  await isShown(tab);
  await expect(frame(tab).getByRole('heading', { level: 1 })).toHaveText('Marigold Lane Bakery');
  await expect(frame(tab).locator('.columns')).toHaveCSS('display', 'grid');
  const picture = frame(tab).locator('.welcome img');
  await expect(picture).toHaveJSProperty('complete', true);
  expect(await picture.evaluate((it: HTMLImageElement) => it.naturalWidth)).toBeGreaterThan(100);
  await expect(leads(tab)).toHaveCount(2);
  await expect(leads(tab).first()).toContainText('E-mail to hello@example.com');
  await expect(leads(tab).last()).toContainText('Phone call to 5550142');
  await isFitForAPhone(tab);

  await tab.getByLabel('Page', { exact: true }).selectOption('contact.html');
  await expect(tab.locator('iframe')).toHaveAttribute('title', /contact\.html/);
  await expect(frame(tab).getByText('Send us a message').first()).toBeVisible();

  // A step past the page, for a finger and for the keyboard.
  await tab.getByRole('link', { name: 'Go on below the page' }).click();
  await expect(tab.getByRole('heading', { name: 'Where these pages lead' })).toBeInViewport();
  await expect(tab.getByRole('heading', { name: 'Where these pages lead' })).toBeFocused();
  // The keyboard goes into the page and out of it again. In WebKit it passes
  // links only when somebody has set that.
  if (browserName !== 'webkit') {
    await tab.locator('iframe').focus();
    const isAtPublish = () =>
      tab.evaluate(() => document.activeElement?.textContent?.trim() === 'Publish');
    for (let n = 0; n < 20 && !(await isAtPublish()); n += 1) await tab.keyboard.press('Tab');
    await expect(button(tab, 'Publish')).toBeFocused();
  }
  await publish(tab, 1);

  // A swapped mail address behind the same text, and nothing else.
  const swapped = bakery().map((file) => ({
    ...file,
    text: file.text?.replace('mailto:hello@example.com', 'mailto:hello@example.com.evil.example'),
  }));
  await send(page, 1, swapped);
  await isShown(tab);
  await expect(leads(tab)).toHaveCount(1);
  await expect(leads(tab)).toContainText('hello@example.com.evil.example');
  await expect(frame(tab).getByRole('link', { name: 'hello@example.com' }).first()).toBeVisible();
  await isFitForAPhone(tab);
});

test('nothing in the frame loads, runs or leads away', async ({ page, site, sandbox }) => {
  const other = await elsewhere();
  await siteFor(page, site, sandbox);
  const from = (at: string, n: string) => `
    <script>new Image().src = '${at}/${n}script'; document.title = 'mine';
      parent.postMessage('hello', '*'); top.location = '${at}/${n}top';</script>
    <script src="${at}/${n}script.js"></script>
    <img src="${at}/${n}picture.png" onerror="fetch('${at}/${n}handler')" alt="">
    <img srcset="${at}/${n}set.png 1x, ${at}/${n}set2.png 2x" alt="">
    <picture><source srcset="${at}/${n}source.webp"><img src="${at}/${n}in-picture.png" alt=""></picture>
    <video src="${at}/${n}film.mp4" poster="${at}/${n}poster.png" autoplay preload="auto"></video>
    <audio src="${at}/${n}sound.mp3" autoplay preload="auto"></audio>
    <input type="image" src="${at}/${n}input.png" alt="x">
    <svg width="9" height="9"><image href="${at}/${n}svg.png" width="9" height="9"/>
      <use href="${at}/${n}use.svg#a"/><a><set attributeName="href" to="${at}/${n}set-link"/></a></svg>
    <iframe src="${at}/${n}frame.html"></iframe>
    <iframe srcdoc="<img src='${at}/${n}inner.png'><link rel=stylesheet href='${at}/${n}inner.css'>"></iframe>
    <object data="${at}/${n}object.svg"></object><embed src="${at}/${n}embed.svg">
    <style>@import "${at}/${n}import.css"; @import url(${at}/${n}import2.css);
      @font-face { font-family: x; src: url(${at}/${n}font.woff2); }
      p { font-family: x; background: url(${at}/${n}css.png); }
      p::before { content: image-set("${at}/${n}image-set.png" 1x); }
      a { cursor: url(${at}/${n}cursor.png), auto; }</style>
    <p style="background-image: url('${at}/${n}attribute.png')">Text</p>
    <link rel="stylesheet" href="${at}/${n}late.css"><link rel="prefetch" href="${at}/${n}prefetch">`;
  const head = (at: string, n: string) => `
    <link rel="preconnect" href="${at}"><link rel="dns-prefetch" href="${at}">
    <link rel="preload" as="image" href="${at}/${n}preload.png">
    <link rel="modulepreload" href="${at}/${n}module.js"><link rel="icon" href="${at}/${n}icon.png">
    <link rel="stylesheet" href="${at}/${n}style.css"><link rel="manifest" href="${at}/${n}app.xml">
    <meta http-equiv="Refresh" content="1;url=${at}/${n}refresh">`;
  // Ahead of its head, too, and on the element that is ahead of everything.
  const hostile = `<!-- first --><html lang="en" style="background: url(${other.address}/html.png)">
    <head><base href="${other.address}/">${head(other.address, '')}${head('', 'own-')}</head>
    <body style="background: url(/own-body.png)" onload="alert(1)" background="${other.address}/body.png">
    <h1>Hostile</h1>${from(other.address, '')}${from('', 'own-')}
    <p><a href="${other.address}/pressed" target="_top">Press me</a>
      <a href="/own-pressed" target="_blank">Or me</a> <a href="#there">Or here</a></p>
    <form action="${other.address}/sent" method="post"><input name="a" autofocus>
      <button>Send it</button></form></body></html>`;

  await openSandbox(page, site, sandbox, null, [{ path: 'index.html', text: hostile }]);
  const tab = await putOnline(page);
  const asked: Request[] = [];
  const dialogs: string[] = [];
  tab.on('dialog', (dialog) => {
    dialogs.push(dialog.message());
    return dialog.dismiss();
  });
  await isShown(tab);
  tab.context().on('request', (request) => asked.push(request));
  // Once more, now that requests are counted from the start.
  await tab.getByLabel('Page', { exact: true }).dispatchEvent('change');
  await expect(frame(tab).getByRole('heading', { level: 1 })).toHaveText('Hostile');
  await expect(tab.locator('iframe')).not.toBeFocused();
  for (const name of ['Press me', 'Or me', 'Or here']) {
    await frame(tab).getByRole('link', { name }).click();
  }
  await frame(tab).getByRole('button', { name: 'Send it' }).click();
  await tab.waitForTimeout(3000);

  // Chromium names those too that a policy stopped before they were sent, and
  // WebKit the parts of its own controls for a film.
  const isSent = (request: Request) =>
    !/^(data|about|blob):/.test(request.url()) &&
    !['csp', 'origin'].includes(request.failure()?.errorText ?? '');
  expect(asked.filter(isSent).map((request) => request.url())).toEqual([]);
  expect(other.seen).toEqual([]);
  expect(other.connections()).toBe(0);
  expect(dialogs).toEqual([]);
  // The page is still in the frame, and the one around it is as it was.
  await expect(frame(tab).getByRole('heading', { level: 1 })).toHaveText('Hostile');
  await expect(heading(tab)).toHaveText('New pages for your site');
  expect(await tab.title()).toBe('New pages for your site');
  expect(tab.url()).toBe(`${site.address}/b/site`);
  expect(tab.context().pages()).toHaveLength(2);
  const reach = await tab.evaluate(() => {
    const frame = document.querySelector('iframe');
    return { document: frame?.contentDocument ?? null, sandbox: frame?.getAttribute('sandbox') };
  });
  expect(reach).toEqual({ document: null, sandbox: '' });

  // The same page where nothing holds it does all of that, so this can fail. It
  // only stays where it is.
  const staying = hostile
    .replaceAll('top.location =', 'void')
    .replaceAll('alert(1)', '')
    .replaceAll('Refresh', 'x');
  const open = await tab.context().newPage();
  other.has(staying);
  await open.goto(other.address, { waitUntil: 'commit' });
  await expect.poll(() => other.seen.length).toBeGreaterThan(20);
  await open.close();
  await other.close();
});

test('each wall holds alone', async ({ page, site, sandbox }) => {
  const other = await elsewhere();
  await siteFor(page, site, sandbox);
  const files = [
    {
      path: 'index.html',
      text: html(
        `<img src="${other.address}/a.png" alt=""><script>parent.document.title = 'mine'</script>`,
        `<style>p { background: url(${other.address}/b.png) }</style>`,
      ),
    },
  ];
  // The policy in the page, in a frame that is not locked and in a page that
  // has no policy itself.
  const { html: made } = await inPage(
    page,
    site.address,
    'preview.js',
    files,
    ({ pageForFrame }, files) =>
      pageForFrame(
        'index.html',
        files.map(({ path, text }: any) => ({
          path,
          bytes: new TextEncoder().encode(text).buffer,
        })),
        location.origin,
      ),
  );
  await page.goto(sandbox);
  await page.evaluate((made) => {
    const frame = document.createElement('iframe');
    frame.srcdoc = made;
    document.body.append(frame);
  }, made as string);
  await expect(page.locator('iframe').contentFrame().locator('img')).toBeAttached();
  await page.waitForTimeout(1000);
  expect(other.seen).toEqual([]);
  expect(await page.title()).toBe('A sandbox');
  await other.close();
});

test('a page brings its styles and pictures with it', async ({ page, site, sandbox }) => {
  await siteFor(page, site, sandbox);
  const picture = { base64: PIXEL.toString('base64') };
  const files: HandedOver[] = [
    {
      path: 'cakes/index.html',
      text: html(
        `<img id="relative" src="../My%20Photo.png" alt=""><img id="root" src="/caf%C3%A9.png" alt="">
         <img id="set" srcset="/a.png 1x, /caf%C3%A9.png 2x" alt=""><img id="gone" src="/gone.png" alt="">
         <img id="own" src="${site.address}/a.png" alt=""><i id="imported">i</i><b id="attribute"
         style="background-image: url('../a.png')">b</b><u id="media">u</u><s id="late">s</s>
         <noscript><em>Only without scripts</em></noscript>
         <iframe srcdoc="<img src='/a.png' alt=''>"></iframe>
         <svg><image id="drawn" href="/a.png"/><image id="drawn-xlink" xlink:href="../a.png"/>
         <a id="link" xlink:href="https://x.example/">a</a></svg>
         <video id="film" poster="/a.png"></video>
         <table id="table" background="/a.png"><tr><td>x</td></tr></table>`,
        `<meta http-equiv="Content-Security-Policy" content="default-src 'none'">
         <link rel="Stylesheet" href="/styles/main.css"><link rel="icon" href="/a.png">
         <link rel="stylesheet" media="print" href="/styles/print.css">`,
      ),
    },
    {
      path: 'styles/main.css',
      text: `@charset "utf-8"; /* @import "never.css"; */ @import url( "more.css" ) screen;
        @layer a; @import 'loop.css' layer(a);
        body { background: url(../My\\ Photo.png) } p::after { content: "</style><h1>Out</h1>" }
        @import "print.css";`,
    },
    {
      path: 'styles/more.css',
      text: '#imported { background: url("../a.png"); color: rgb(1, 2, 3)',
    },
    {
      path: 'styles/loop.css',
      text: '@import "main.css"; @import "loop.css"; u { color: rgb(4, 5, 6) }',
    },
    { path: 'styles/print.css', text: '* { color: rgb(9, 9, 9) !important }' },
    { path: 'My Photo.png', ...picture },
    { path: 'café.png', ...picture },
    { path: 'a.png', ...picture },
  ];
  await openSandbox(page, site, sandbox, null, files);
  const tab = await putOnline(page);
  await isShown(tab);
  const inFrame = frame(tab);
  const width = (id: string) =>
    inFrame.locator(id).evaluate((it: HTMLImageElement) => it.naturalWidth);
  for (const id of ['#relative', '#root', '#own']) {
    await expect.poll(() => width(id), id).toBe(1);
  }
  await expect(inFrame.locator('#set')).toHaveJSProperty('complete', true);
  await expect(inFrame.locator('#set')).toHaveJSProperty(
    'currentSrc',
    `data:image/png;base64,${picture.base64}`,
  );
  await expect(inFrame.locator('#gone')).toBeAttached();
  expect(await width('#gone')).toBe(0);
  const background = /^url\("data:image\/png;base64,/;
  await expect(inFrame.locator('body')).toHaveCSS('background-image', background);
  await expect(inFrame.locator('#imported')).toHaveCSS('background-image', background);
  await expect(inFrame.locator('#imported')).toHaveCSS('color', 'rgb(1, 2, 3)');
  await expect(inFrame.locator('#attribute')).toHaveCSS('background-image', background);
  await expect(inFrame.locator('#media')).toHaveCSS('color', 'rgb(4, 5, 6)');
  const data = /^data:image\/png;base64,/;
  await expect(inFrame.locator('#drawn')).toHaveAttribute('href', data);
  await expect(inFrame.locator('#drawn-xlink')).toHaveAttribute('xlink:href', data);
  await expect(inFrame.locator('#film')).toHaveAttribute('poster', data);
  await expect(inFrame.locator('#table')).toHaveCSS('background-image', background);
  await expect(inFrame.locator('#link')).toHaveAttribute('href', 'javascript:void 0');
  expect(await inFrame.locator('#link').getAttribute('xlink:href')).toBeNull();
  await expect(inFrame.locator('h1')).toHaveCount(0);
  await expect(inFrame.locator('link')).toHaveCount(0);
  await expect(inFrame.getByText('Only without scripts')).toBeHidden();
  await expect(inFrame.frameLocator('iframe').locator('img')).toHaveJSProperty('naturalWidth', 1);
});

test('a page is seen as the site will draw it', async ({ page, site, sandbox }) => {
  await siteFor(page, site, sandbox);
  const picture = { base64: PIXEL.toString('base64') };
  // Each ends in something that is open, which a browser closes there.
  const ends = ['', ' /* b', ' content: "b', ' background: url(b', ' --b: (', '} b { c: d', '} }'];
  const styles = ends.map((end, n) => ({
    path: `${n}.css`,
    text: `#open${n} { color: rgb(1, 2, ${n});${end}`,
  }));
  const drawing = (body: string) =>
    `<svg xmlns="http://www.w3.org/2000/svg" xmlns:l="http://www.w3.org/1999/xlink">${body}</svg>`;
  const use = (id: string) => `<svg id="${id}"><use href="/icons.svg#${id}"/></svg>`;
  await openSandbox(page, site, sandbox, null, [
    {
      path: 'index.html',
      text: html(
        `${ends.map((_, n) => `<i id="open${n}">i</i>`).join('')}<b id="after">b</b>
         <u id="set">u</u><s id="webkit-set">s</s><b id="fill">b</b><svg id="twice">
         <use href="/icons.svg#mail"/><use xlink:href="icons.svg#mail"/></svg>${use('nested')}`,
        `<link rel="stylesheet" href="main.css">`,
      ),
    },
    {
      path: 'main.css',
      text: `${ends.map((_, n) => `@import "${n}.css" screen;`).join('')}
        #after { color: rgb(7, 8, 9) }
        .it\\'s { top: 0 } #set { background: image-set("a.png" type("image/png") 1x, url(a.png) 2x) }
        #webkit-set { background: -webkit-image-set('a.png' 1x) }`,
    },
    ...styles,
    { path: 'a.png', ...picture },
    {
      path: 'icons.svg',
      text: drawing(
        `<symbol id="mail" viewBox="0 0 9 9"><rect id="fill" width="9" height="9" fill="url(#paint)"/></symbol>
         <linearGradient id="paint"><stop stop-color="#123456"/></linearGradient>
         <g id="nested"><use l:href="#mail" width="9" height="9"/><image l:href="a.png" width="9" height="9"/></g>
         <g id="further"><rect width="9" height="9"/><use href="other.svg#gone"/><use href="styled.svg#x"/></g>`,
      ),
    },
    { path: 'styled.svg', text: drawing('<style>rect { fill: red }</style><rect id="x"/>') },
    { path: 'further.html', text: html(`<h1>Further</h1>${use('further')}`) },
    { path: 'gone.html', text: html(`<h1>Gone</h1>${use('not-there')}<img src="gone.png">`) },
    {
      path: 'inner.html',
      text: html(
        `<h1>Inner</h1><iframe srcdoc="&lt;noscript>&lt;/noscript>&lt;!-- noframes noembed -->"></iframe>`,
      ),
    },
    { path: 'old.html', text: '<h1>Old</h1>' },
  ]);
  const tab = await putOnline(page);
  await isShown(tab);
  const inFrame = frame(tab);
  const note = tab.locator('[data-seen-note]');
  for (const n of ends.keys()) {
    await expect(inFrame.locator(`#open${n}`)).toHaveCSS('color', `rgb(1, 2, ${n})`);
  }
  await expect(inFrame.locator('#after')).toHaveCSS('color', 'rgb(7, 8, 9)');
  for (const id of ['#set', '#webkit-set']) {
    const is = await inFrame.locator(id).evaluate((it) => getComputedStyle(it).backgroundImage);
    expect(is).toMatch(/^(-webkit-)?image-set\(url\("data:image\/png;base64,/);
    expect(is).not.toContain('a.png');
  }
  // The drawing is there, and its names are not those of the page.
  const drawn = (id: string) =>
    inFrame.locator(id).evaluate((it) => (it as SVGGraphicsElement).getBoundingClientRect().width);
  for (const id of ['#twice use >> nth=0', '#twice use >> nth=1', '#nested use']) {
    expect(await drawn(id), id).toBeGreaterThan(0);
  }
  await expect(inFrame.locator('#fill')).toHaveCount(1);
  const painted = await inFrame.locator('symbol rect').first().getAttribute('fill');
  const paint = /^url\("?#(.+?)"?\)$/.exec(painted ?? '')?.[1];
  await expect(inFrame.locator(`[id="${paint}"] stop`)).toHaveCount(1);
  await expect(note).toBeHidden();

  const choice = tab.getByLabel('Page', { exact: true });
  const shows = async (path: string, title: string) => {
    await choice.selectOption(path);
    await expect(inFrame.getByRole('heading', { level: 1 })).toHaveText(title);
  };
  await shows('further.html', 'Further');
  expect(await drawn('#further use')).toBeGreaterThan(0);
  await expect(note).toContainText('some pictures or styles are missing');
  // What is not on the site is not missing here.
  await shows('gone.html', 'Gone');
  await expect(note).toBeHidden();
  await shows('inner.html', 'Inner');
  expect(await inFrame.locator('iframe').getAttribute('srcdoc')).toBeNull();
  await expect(note).toContainText('some pictures or styles are missing');
  await shows('old.html', 'Old');
  await expect(note).toContainText('does not begin with <!doctype html>');
  await isFitForAPhone(tab);
});

test('no page in the frame connects to another site', async ({
  playwright,
  browserName,
  launchOptions,
  site,
}) => {
  test.slow();
  await site.start('0'.repeat(64));
  // Playwright starts Chromium with what keeps it from connecting ahead, and by
  // default without its window, where it does not do that either.
  const browser = await playwright[browserName].launch({
    ...launchOptions,
    ...(browserName === 'chromium' && {
      channel: 'chromium',
      ignoreDefaultArgs: ['--disable-background-networking'],
    }),
  });
  const tab = await browser.newPage();
  /** How many connections there are when the page is in the frame, and pressed. */
  const connects = async (pageOf: (at: string) => string, isCleaned: boolean) => {
    // Another one each time: a connection that is open is used again.
    const other = await elsewhere();
    const text = pageOf(other.address);
    const made = await inPage(
      tab,
      site.address,
      'preview.js',
      { text, isCleaned },
      ({ pageForFrame }, { text, isCleaned }) => {
        const bytes = new TextEncoder().encode(text).buffer;
        const files = [{ path: 'index.html', bytes }];
        const { html } = pageForFrame('index.html', files, location.origin);
        const frame = document.createElement('iframe');
        frame.setAttribute('sandbox', '');
        frame.style.cssText = 'position: fixed; inset: 0; width: 300px; height: 300px; z-index: 9';
        frame.srcdoc = isCleaned ? (html ?? '') : text;
        document.body.append(frame);
        return html as string | null;
      },
    );
    await tab.waitForTimeout(700);
    await tab.mouse.move(100, 100);
    await tab.waitForTimeout(300);
    await tab.mouse.down();
    await tab.waitForTimeout(100);
    await tab.mouse.up();
    await tab.waitForTimeout(500);
    const count = other.connections();
    await other.close();
    return { count, made };
  };

  const hint = (at: string) => `<link rel="preconnect" href="${at}">`;
  const inFrame = (at: string) => `<iframe src="${at}/frame"></iframe>`;
  const drawn = (inner: string) =>
    `<svg width="300" height="300"><a href="#">${inner}<rect width="300" height="300"/></a></svg>`;
  const set = (at: string) => drawn(`<set attributeName="href" to="${at}/set"/>`);
  // Read once, what is in the `<style>` is text. Read again, it is not.
  const twice = (inner: string) =>
    `<form><math><mtext></form><form><mglyph><style><img>${inner}</style></mglyph></form></mtext></math></form>`;

  // As they are, these connect, so the test can see it. Firefox never does.
  const seen = { chromium: [inFrame, set], webkit: [hint], firefox: [] }[browserName];
  for (const pageOf of seen) {
    expect((await connects(pageOf, false)).count, pageOf('')).toBeGreaterThan(0);
  }

  for (const pageOf of [
    hint,
    inFrame,
    set,
    (at: string) => `<frameset><frame src="${at}/frame"></frameset>`,
    (at: string) =>
      drawn(`<animate attributeName=" xlink:href " values="${at}/a;${at}/b" dur="1s"/>`),
    (at: string) => twice(hint(at)),
    (at: string) => twice(`<a href="${at}/a" style="display:block;font-size:90px">PRESS</a>`),
  ]) {
    const { count, made } = await connects(pageOf, true);
    expect(count, pageOf('')).toBe(0);
    expect(made, pageOf('')).toMatch(/^<!doctype html><meta http-equiv=/);
    expect(made, pageOf('')).not.toMatch(/<link|<i?frame[^>]* src=|<set|<animate/);
  }
  await browser.close();
});

test('a page that would still connect or lead away is not shown', async ({ page, site }) => {
  await site.start('0'.repeat(64));
  const texts = [
    '<p>Text</p><iframe></iframe><a href="javascript:void 0">a</a>',
    '<link rel="preconnect" href="https://x.example/">',
    '<template><link rel="preconnect" href="https://x.example/"></template>',
    '<base href="https://x.example/">',
    '<meta http-equiv="refresh" content="0;url=https://x.example/">',
    '<a href="https://x.example/">a</a>',
    '<svg><a xlink:href="https://x.example/">a</a></svg>',
    '<svg><a><set attributeName="href" to="https://x.example/"/></a></svg>',
    '<iframe src="https://x.example/"></iframe>',
    '<iframe srcdoc="<p>Text</p>"></iframe>',
  ];
  const are = await inPage(page, site.address, 'preview.js', texts, (module, texts) => {
    const { html } = module.pageForFrame(
      'a.html',
      [{ path: 'a.html', bytes: new ArrayBuffer(0) }],
      location.origin,
    );
    return texts.map((text) => module.isHarmless(html + text));
  });
  expect(are).toEqual(texts.map((_, n) => n === 0));
});

test('every way that leads away is found', async ({ page, site }) => {
  await site.start('0'.repeat(64));
  const at = 'https://x.example/';
  const cases: Record<string, string[]> = {
    // Each address is named by what leads to it.
    'a.html': [
      `<a href="${at}link">a</a><map><area href="${at}area"></map>`,
      `<form action="${at}form"><button formaction="${at}button"></button>`,
      `<input type="submit" formaction="${at}input"></form>`,
      `<meta http-equiv="Refresh" content="5; url='${at}refresh'">`,
      `<link rel="canonical" href="${at}canonical"><link rel="stylesheet" href="${at}no-style">`,
      `<svg><a href="${at}svg"></a><a xlink:href="${at}xlink"></a>`,
      `<a><set attributeName="href" to="${at}set"/>`,
      `<animate attributeName="xlink:href" values="#a;${at}animate"/></a></svg>`,
      `<math><mi href="${at}math">x</mi></math>`,
      `<div><template shadowrootmode="open"><a href="${at}shadow">a</a></template></div>`,
      `<iframe srcdoc="<a target=_top href='${at}inner'>a</a>"></iframe>`,
      `<noscript><p title="</noscript><a href='${at}after-noscript'>a</a>">`,
      `<img src="${at}no-picture"><script src="${at}no-script"></script>`,
    ],
    'b.svg': [
      `<svg xmlns="http://www.w3.org/2000/svg" xmlns:l="http://www.w3.org/1999/xlink">`,
      `<a href="${at}drawing"/><a l:href="${at}drawing-xlink"/><a><set attributeName="l:href" to="${at}drawing-set"/></a></svg>`,
    ],
    'c.xml': [
      `<x xmlns:h="http://www.w3.org/1999/xhtml" xmlns:l="http://www.w3.org/1999/xlink">`,
      `<h:a href="${at}xhtml"/><y l:type="simple" l:href="${at}simple"/><link href="${at}no-link"/></x>`,
    ],
  };
  const found = await inPage(page, site.address, 'leads.js', cases, ({ leadsOf }, cases) =>
    Object.entries(cases).map(([path, parts]) => {
      const bytes = new TextEncoder().encode(parts.join('')).buffer;
      const { found, isWhole } = leadsOf({ path, bytes }, location.origin);
      return [isWhole, [...found.values()].map(({ to }) => to.pathname.slice(1)).sort()];
    }),
  );
  expect(found).toEqual([
    [
      true,
      [
        ...['after-noscript', 'animate', 'area', 'button', 'canonical', 'form', 'inner', 'input'],
        ...['link', 'math', 'refresh', 'set', 'shadow', 'svg', 'xlink'],
      ],
    ],
    [true, ['drawing', 'drawing-set', 'drawing-xlink']],
    [true, ['simple', 'xhtml']],
  ]);

  // What cannot be read is said to be so, and is not taken for empty.
  const broken = await inPage(page, site.address, 'leads.js', null, ({ leadsOf }) => {
    const read = (path: string, bytes: Uint8Array) =>
      leadsOf({ path, bytes: bytes.buffer }, location.origin);
    const text = (it: string) => new TextEncoder().encode(it);
    const wide = (it: string) =>
      Uint8Array.from([...it].flatMap((c) => [c.charCodeAt(0) & 255, c.charCodeAt(0) >> 8]));
    return [
      read('a.svg', text('<svg><a href="https://x.example/">')).isWhole,
      read('a.svg', wide('<svg xmlns="http://www.w3.org/2000/svg"/>')).isWhole,
      read('a.html', text('<noscript></noscript><!-- noframes noembed -->')).isWhole,
      read(
        'a.xml',
        text(
          '<?xml-stylesheet type="text/xsl" href="#s"?><a xmlns="http://www.w3.org/1999/xhtml"/>',
        ),
      ).isWhole,
      read('a.html', wide('\ufeff<a href="https://x.example/">a</a>')).found.size,
    ];
  });
  expect(broken).toEqual([false, false, false, false, 1]);
});

test('an address that relative links start from cannot be another site', async ({
  page,
  site,
  sandbox,
}) => {
  await siteFor(page, site, sandbox);
  const text = html(
    '<a href="next.html">Next</a><img src="a.png" alt="">',
    '<base href="https://x.example/">',
  );
  await openSandbox(page, site, sandbox, null, [
    { path: 'index.html', text },
    { path: 'a.png', base64: PIXEL.toString('base64') },
  ]);
  const tab = await putOnline(page);
  await isShown(tab);
  await expect(saysOfLeads(tab)).toHaveText(NOTHING_NEW);
  await expect(tab.getByText(/^Numbers written as text/)).toBeVisible();
  await expect(frame(tab).locator('img')).toHaveJSProperty('naturalWidth', 1);
  await expect(frame(tab).locator('base')).toHaveCount(0);
  await publish(tab, 1);
  // Which is what a visitor's browser makes of it.
  await tab.goto(site.address);
  await expect(tab.getByRole('link')).toHaveJSProperty('href', `${site.address}/next.html`);
});

test('many and long addresses stay readable on a phone', async ({ page, site, sandbox }) => {
  await siteFor(page, site, sandbox);
  const hidden = `https://www.bakery.example@${'long.'.repeat(30)}evil.example/${'x'.repeat(2000)}`;
  const many = Array.from({ length: 120 }, (_, n) => `<a href="https://s${n}.example/">${n}</a>`);
  const text = html(
    `<a href="${hidden}">a</a><a href="mailto:a@a.example?bcc=b@b.example">b</a>
     <form action="https://forms.example/x"></form>${many.join('')}`,
  );
  await openSandbox(page, site, sandbox, null, [
    { path: 'index.html', text },
    { path: 'menu.pdf', size: 10 },
  ]);
  const tab = await putOnline(page);
  await isShown(tab);
  await expect(tab.getByText('New addresses (123)')).toBeVisible();
  await expect(leads(tab).first()).toBeHidden();
  await expect(tab.getByText(/^Links in these files are not looked at: .*menu\.pdf/)).toBeVisible();
  await isFitForAPhone(tab);
  await tab.getByText('New addresses (123)').click();
  await expect(leads(tab)).toHaveCount(50);
  await expect(leads(tab).nth(0)).toContainText('E-mail to a@a.example, b@b.example');
  await isFitForAPhone(tab);
  for (const count of [100, 123]) {
    await tab.getByRole('button', { name: /^Show more/ }).click();
    await expect(leads(tab)).toHaveCount(count);
  }
  await expect(tab.getByRole('button', { name: /^Show more/ })).toBeHidden();
  await expect(leads(tab).last()).toContainText(
    'A form that will not work on your site. It names: forms.example',
  );
  const strange = leads(tab).filter({ hasText: 'evil.example' });
  await expect(strange.locator('strong')).toHaveText(`${'long.'.repeat(30)}evil.example`);
  await isFitForAPhone(tab);
});

test('what is online and cannot be read is said to', async ({ page, site, sandbox }) => {
  await siteFor(page, site, sandbox);
  const pageWith = (more: string) => html(`<a href="mailto:a@a.example">Write to us</a>${more}`);
  await openSandbox(page, site, sandbox, null, [{ path: 'index.html', text: pageWith('') }]);
  const tab = await putOnline(page);
  await publish(tab, 1);
  const files = '**/b/site/api/files/*';
  await tab.route(files, (route) => route.abort());
  await send(page, 1, [{ path: 'index.html', text: pageWith('new') }]);
  await isShown(tab);
  await expect(leads(tab)).toHaveCount(1);
  await expect(tab.getByText(/^Some of these may already be on your site/)).toBeVisible();
  await isFitForAPhone(tab);
  await tab.unroute(files);
  await button(tab, 'Look again').click();
  await expect(saysOfLeads(tab)).toHaveText(NOTHING_NEW);
  await expect(button(tab, 'Look again')).toBeHidden();

  // The site lost it.
  site.damage(pageWith(''));
  await send(page, 1, [{ path: 'index.html', text: pageWith('newer') }]);
  await button(tab, 'Show the newer pages').click();
  await isShown(tab);
  await expect(tab.getByText(/^Some of these may already be on your site/)).toBeVisible();
  await publish(tab, 2);
});

test('a large site stays usable', async ({ page, site, sandbox }) => {
  await siteFor(page, site, sandbox, { IMPRESSPRESS__SITE__MAX_FILES: '2000' });
  // 10 MB of pictures in one page, one of them a thousand times, and many pages.
  const pictures = Array.from({ length: 19 }, (_, n) => ({ path: `${n}.png`, size: 500_000 }));
  const shown = pictures.map(({ path }) => `<img src="${path}" alt="">`).join('');
  const often = '<img src="1.png" alt="">'.repeat(1000);
  const more = Array.from({ length: 1900 }, (_, n) => ({
    path: `more/${n}.html`,
    text: html(`<a href="https://a${n % 3}.example/">${n}</a>`),
  }));
  await openSandbox(page, site, sandbox, null, [
    { path: 'index.html', text: html(`<h1>All</h1>${shown}`) },
    { path: 'often.html', text: html(`<h1>Often</h1>${often}`) },
    ...pictures,
    ...more,
  ]);
  const tab = await putOnline(page);
  // These are a lot of files for a machine that is busy with other things.
  await expect(heading(tab)).toHaveText('New pages for your site', { timeout: 20_000 });
  await isShown(tab);
  await expect(frame(tab).getByRole('heading', { level: 1 })).toHaveText('All');
  await expect(tab.locator('[data-seen-note]')).toBeHidden();
  await expect(leads(tab)).toHaveCount(3);
  const choice = tab.getByLabel('Page', { exact: true });
  const began = Date.now();
  await choice.selectOption('often.html');
  await expect(frame(tab).getByRole('heading', { level: 1 })).toHaveText('Often');
  await expect(tab.locator('[data-seen-note]')).toContainText('styles are missing');
  await choice.selectOption('more/7.html');
  await expect(frame(tab).getByRole('link', { name: '7' })).toBeVisible();
  expect(Date.now() - began).toBeLessThan(15_000);
  await button(tab, 'Do not publish them').click();
  await expect(heading(tab)).toHaveText('Your site');

  // No page that was looked at is a step back in the tab.
  expect(await tab.evaluate(() => history.length)).toBeLessThanOrEqual(2);
  await expect(status(tab).first()).toBeAttached();
});
