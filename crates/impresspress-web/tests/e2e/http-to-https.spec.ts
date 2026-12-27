import { execFileSync } from 'node:child_process';
import { mkdtempSync, readFileSync, rmSync } from 'node:fs';
import { createServer, type IncomingMessage, type ServerResponse } from 'node:http';
import { createServer as createTlsServer } from 'node:https';
import { connect, type AddressInfo, type Server, type Socket } from 'node:net';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { test, expect, type Browser, type Page } from '@playwright/test';

/**
 * The boot page on plain http goes to the same address over https, where that
 * answers. The browser reaches `lan.test` through a proxy of the test's own, so
 * http and https have their usual ports, in every engine.
 */

const PKG = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../../pkg');
const SENTENCE = /only runs over https or on localhost/;
const ADDRESS = 'lan.test/a/page?next=1#part';

type Answer = (request: IncomingMessage, response: ServerResponse) => void;

/** The page that stays offers the way to https itself, in a size for a finger. */
async function offersHttps(page: Page, address: string) {
  await expect(page.locator('#status')).toHaveText(SENTENCE, { timeout: 20_000 });
  const link = page.getByRole('link', { name: 'Open this page over https' });
  await expect(link).toHaveJSProperty('href', `https://${address}`);
  expect((await link.boundingBox())!.height).toBeGreaterThanOrEqual(44);
  expect(page.url()).toBe(`http://${address}`);
}

const app: Answer = (request, response) => {
  if (request.url!.endsWith('/slow')) {
    response.setHeader('content-type', 'text/html');
    setTimeout(() => response.end('<p id="slow">the page asked for</p>'), 3_000);
    return;
  }
  const script = request.url!.endsWith('/loader.js');
  response.setHeader('content-type', script ? 'text/javascript' : 'text/html');
  response.end(readFileSync(path.join(PKG, script ? 'loader.js' : 'index.html')));
};

let tls: { key: Buffer; cert: Buffer };
test.beforeAll(() => {
  const dir = mkdtempSync(path.join(tmpdir(), 'http-to-https-'));
  const [key, cert] = [path.join(dir, 'key.pem'), path.join(dir, 'cert.pem')];
  execFileSync(
    'openssl',
    ['req', '-x509', '-newkey', 'rsa:2048', '-nodes', '-days', '2', '-subj', '/CN=lan.test',
      '-addext', 'subjectAltName=DNS:lan.test', '-keyout', key, '-out', cert],
    { stdio: 'ignore' },
  );
  tls = { key: readFileSync(key), cert: readFileSync(cert) };
  rmSync(dir, { recursive: true });
});

/** `https` answers at lan.test:443; `trusted` says whether the browser takes its certificate. */
async function visit(
  browser: Browser,
  { https, trusted = true }: { https: Answer; trusted?: boolean },
  body: (at: { page: Page; asked: string[]; overHttp: string[] }) => Promise<void>,
) {
  const asked: string[] = [];
  const overHttp: string[] = [];
  const sockets = new Set<Socket>();
  const secure = createTlsServer(tls, (request, response) => {
    asked.push(`${request.url} ${request.headers.referer ?? '-'} ${request.headers.cookie ?? '-'}`);
    https(request, response);
  });
  const proxy = createServer((request, response) => {
    overHttp.push(request.url!);
    app(request, response);
  });
  proxy.on('connect', (request, client: Socket) => {
    if (request.url !== 'lan.test:443') return client.destroy();
    const server = connect((secure.address() as AddressInfo).port, '127.0.0.1', () => {
      client.write('HTTP/1.1 200 OK\r\n\r\n');
      client.pipe(server).pipe(client);
    });
    for (const socket of [client, server]) {
      sockets.add(socket);
      socket.on('error', () => {});
    }
  });
  const listen = (server: Server) =>
    new Promise<void>((ready) => server.listen(0, '127.0.0.1', () => ready()));
  await Promise.all([listen(secure), listen(proxy)]);
  const context = await browser.newContext({
    ignoreHTTPSErrors: trusted,
    proxy: { server: `http://127.0.0.1:${(proxy.address() as AddressInfo).port}` },
  });
  try {
    await body({ page: await context.newPage(), asked, overHttp });
  } finally {
    await context.close();
    for (const socket of sockets) socket.destroy();
    proxy.close();
    secure.close();
  }
}

const arrived: Answer = (_, response) => {
  response.setHeader('content-type', 'text/html');
  response.end('<p id="arrived">https</p>');
};

test('where https answers, if only after seconds, the page goes there, and Back does not lead to it again', async ({ browser }) => {
  const slowly: Answer = (request, response) => {
    setTimeout(() => arrived(request, response), request.url === '/' ? 4_000 : 0);
  };
  await visit(browser, { https: slowly }, async ({ page, asked }) => {
    await page.context().addCookies([
      { name: 'seen', value: '1', domain: 'lan.test', path: '/', secure: true, sameSite: 'None' },
    ]);
    await page.goto('about:blank');
    await page.goto(`http://${ADDRESS}`, { waitUntil: 'commit' });
    await expect(page.locator('#arrived')).toBeVisible({ timeout: 20_000 });
    expect(page.url()).toBe(`https://${ADDRESS}`);
    // The question names neither the page nor its query, and carries no cookie.
    expect(asked[0]).toBe('/ - -');
    expect(asked[1]).toMatch(/^\/a\/page\?next=1 .* seen=1$/);
    await page.goBack();
    expect(page.url()).toBe('about:blank');
  });
});

for (const [what, at] of [
  ['has a certificate the browser does not take', { https: arrived, trusted: false }],
  ['never answers', { https: () => {} }],
] as const) {
  test(`where https ${what}, the page stays and says what it needs`, async ({ browser }) => {
    await visit(browser, at, async ({ page }) => {
      await page.goto(`http://${ADDRESS}`, { waitUntil: 'commit' });
      await offersHttps(page, ADDRESS);
    });
  });
}

test('at a port without https the page stays', async ({ browser }) => {
  await visit(browser, { https: arrived }, async ({ page, asked }) => {
    await page.goto('http://lan.test:8080/', { waitUntil: 'commit' });
    await offersHttps(page, 'lan.test:8080/');
    expect(asked).toEqual([]);
  });
});

test('where https leads back to http, however late, the page tries once and stays', async ({ browser }) => {
  const back: Answer = (request, response) => {
    response.writeHead(302, { location: `http://lan.test${request.url}` }).end();
  };
  await visit(browser, { https: back }, async ({ page, overHttp }) => {
    // Each load of the page is a minute after the one before.
    await page.addInitScript(() => {
      const load = Number(sessionStorage.getItem('load')) + 1;
      sessionStorage.setItem('load', String(load));
      const now = Date.now;
      Date.now = () => now() + load * 60_000;
    });
    await page.goto(`http://${ADDRESS}`, { waitUntil: 'commit' });
    await offersHttps(page, ADDRESS);
    await page.waitForTimeout(2_000);
    // The question itself is led back too, to `/`.
    expect(overHttp.filter((url) => url.endsWith('/a/page?next=1')), String(overHttp)).toHaveLength(2);
    await offersHttps(page, ADDRESS);
  });
});

for (const [what, loads, next] of [
  ['query', 2, (n: number) => `/a/page?next=${n}`],
  ['path', 11, (n: number) => `/a/page/${n}?next=1`],
] as const) {
  test(`where https leads back to another ${what} each time, the page stays in the end`, async ({ browser }) => {
    let trips = 0;
    const back: Answer = (request, response) => {
      const to = request.url === '/' ? '/' : next((trips += 1));
      response.writeHead(302, { location: `http://lan.test${to}` }).end();
    };
    await visit(browser, { https: back }, async ({ page, overHttp }) => {
      await page.goto(`http://${ADDRESS}`, { waitUntil: 'commit' });
      await expect(page.locator('#status')).toHaveText(SENTENCE, { timeout: 20_000 });
      await page.waitForTimeout(1_000);
      expect(overHttp.filter((url) => url.includes('next='))).toHaveLength(loads);
      const kept = await page.evaluate(() => JSON.stringify({ ...sessionStorage }));
      expect(kept).toContain('/a/page');
      expect(kept).not.toMatch(/next|part/);
    });
  });
}

test('another http address in the same tab goes to https as well', async ({ browser }) => {
  await visit(browser, { https: arrived }, async ({ page }) => {
    for (const address of [ADDRESS, 'lan.test/b']) {
      await page.goto(`http://${address}`, { waitUntil: 'commit' });
      await expect(page).toHaveURL(`https://${address}`);
    }
  });
});

test('a link followed while the page looks for https leads where it says', async ({ browser }) => {
  const late: Answer = (request, response) => {
    setTimeout(() => arrived(request, response), 1_500);
  };
  await visit(browser, { https: late }, async ({ page, asked }) => {
    await page.goto(`http://${ADDRESS}`, { waitUntil: 'commit' });
    await expect(page.locator('#status')).toHaveText('Looking for the https address of this page…');
    await page.evaluate(() => {
      const link = document.createElement('a');
      link.href = '/slow';
      link.textContent = 'elsewhere';
      document.body.append(link);
    });
    await page.getByText('elsewhere').click({ noWaitAfter: true });
    await expect(page.locator('#slow')).toBeVisible();
    expect(page.url()).toBe('http://lan.test/slow');
    expect(asked).toHaveLength(1);
  });
});

test('in a frame the page stays', async ({ browser }) => {
  await visit(browser, { https: arrived }, async ({ page, asked }) => {
    await page.route('http://other.test/', (route) =>
      route.fulfill({ contentType: 'text/html', body: '<iframe src="http://lan.test/framed"></iframe>' }));
    await page.goto('http://other.test/');
    await expect(page.frameLocator('iframe').locator('#status')).toHaveText(SENTENCE);
    await expect(page.frameLocator('iframe').getByRole('link')).toHaveCount(0);
    expect(asked).toEqual([]);
  });
});
