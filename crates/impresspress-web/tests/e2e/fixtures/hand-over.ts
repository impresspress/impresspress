import { readFileSync } from 'node:fs';
import { createServer } from 'node:http';
import type { AddressInfo } from 'node:net';

const PAGE = readFileSync(new URL('./hand-over.html', import.meta.url));

/** One file that is handed over: with this text, with these bytes, or this large. */
export type HandedOver = { path: string; text?: string; base64?: string; size?: number };

/** A server on this computer with the page that hands files over to a site. */
export async function handOverServer() {
  const server = createServer((_request, response) => {
    response.writeHead(200, { 'Content-Type': 'text/html; charset=utf-8' }).end(PAGE);
  });
  await new Promise<void>((resolve) => server.listen(0, 'localhost', resolve));
  const { port } = server.address() as AddressInfo;
  return {
    address: `http://localhost:${port}`,
    close: () => {
      server.closeAllConnections();
      return new Promise((resolve) => server.close(resolve));
    },
  };
}
