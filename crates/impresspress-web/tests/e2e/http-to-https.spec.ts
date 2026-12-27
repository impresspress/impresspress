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

const app: Answer = (request, response) => {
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
    asked.push(`${request.url} ${request.headers.referer ?? '-'}`);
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

test('where https answers, the page goes there, and Back does not lead to it again', async ({ browser }) => {
  await visit(browser, { https: arrived }, async ({ page, asked }) => {
    await page.goto('about:blank');
    await page.goto(`http://${ADDRESS}`, { waitUntil: 'commit' });
    await expect(page.locator('#arrived')).toBeVisible();
    expect(page.url()).toBe(`https://${ADDRESS}`);
    // The question names neither the page nor its query.
    expect(asked[0]).toBe('/ -');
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
      await expect(page.locator('#status')).toHaveText(SENTENCE);
      expect(page.url()).toBe(`http://${ADDRESS}`);
    });
  });
}

test('at a port without https the page stays', async ({ browser }) => {
  await visit(browser, { https: arrived }, async ({ page, asked }) => {
    await page.goto('http://lan.test:8080/', { waitUntil: 'commit' });
    await expect(page.locator('#status')).toHaveText(SENTENCE);
    expect(asked).toEqual([]);
  });
});

test('where https leads back to http, the page tries once and stays', async ({ browser }) => {
  const back: Answer = (request, response) => {
    response.writeHead(302, { location: `http://lan.test${request.url}` }).end();
  };
  await visit(browser, { https: back }, async ({ page, overHttp }) => {
    await page.goto(`http://${ADDRESS}`, { waitUntil: 'commit' });
    await expect(page.locator('#status')).toHaveText(SENTENCE);
    await page.waitForTimeout(2_000);
    // The question itself is led back too, to `/`.
    expect(overHttp.filter((url) => url.endsWith('/a/page?next=1')), String(overHttp)).toHaveLength(2);
    await expect(page.locator('#status')).toHaveText(SENTENCE);
  });
});

test('in a frame the page stays', async ({ browser }) => {
  await visit(browser, { https: arrived }, async ({ page, asked }) => {
    await page.route('http://other.test/', (route) =>
      route.fulfill({ contentType: 'text/html', body: '<iframe src="http://lan.test/framed"></iframe>' }));
    await page.goto('http://other.test/');
    await expect(page.frameLocator('iframe').locator('#status')).toHaveText(SENTENCE);
    expect(asked).toEqual([]);
  });
});
