import { spawn, type ChildProcess } from 'node:child_process';
import { createHash, randomInt } from 'node:crypto';
import { mkdtempSync, rmSync } from 'node:fs';
import { networkInterfaces, tmpdir } from 'node:os';
import { join } from 'node:path';
import { createInterface } from 'node:readline';
import { fileURLToPath } from 'node:url';

const SERVER = fileURLToPath(
  new URL('../../../../../target/debug/examples/live-site', import.meta.url),
);

const DIGITS = '0123456789abcdefghjkmnpqrstvwxyz';

/** A one-time code, and the fingerprint that the site's setting has of it. */
export function oneTimeCode() {
  const digits = Array.from({ length: 32 }, () => DIGITS[randomInt(DIGITS.length)]);
  const code = `code_${digits.join('')}`;
  return { code, fingerprint: createHash('sha256').update(code).digest('hex') };
}

/** An address of this computer in its network, if it has one. */
export function networkAddress(): string | undefined {
  const all = Object.values(networkInterfaces()).flatMap((addresses) => addresses ?? []);
  return all.find((it) => it.family === 'IPv4' && !it.internal)?.address;
}

/** A site in a folder of its own, which can be stopped and started again. */
export class LiveSite {
  private readonly folder = mkdtempSync(join(tmpdir(), 'live-site-'));
  private server?: ChildProcess;
  port = 0;

  /** The address on this computer. */
  get address() {
    return `http://localhost:${this.port}`;
  }

  /**
   * Start the site, which takes the one-time code with this fingerprint. The
   * second time it is at the address it had.
   */
  async start(fingerprint: string) {
    const server = spawn(SERVER, [`0.0.0.0:${this.port}`], {
      cwd: this.folder,
      env: { PATH: process.env.PATH, IMPRESSPRESS__SITE__CODE_FINGERPRINT: fingerprint },
      stdio: ['ignore', 'pipe', 'inherit'],
    });
    this.server = server;
    const log: string[] = [];
    this.port = await new Promise((resolve, reject) => {
      server.on('error', reject);
      server.on('exit', () => reject(new Error(`the site stopped:\n${log.join('\n')}`)));
      createInterface({ input: server.stdout }).on('line', (line) => {
        log.push(line);
        const listens = /event="listening" addr=\S+:(\d+)/.exec(line);
        if (listens) resolve(Number(listens[1]));
      });
    });
  }

  async stop() {
    const { server } = this;
    this.server = undefined;
    if (!server || server.exitCode !== null) return;
    server.removeAllListeners('exit');
    const stopped = new Promise((resolve) => server.once('exit', resolve));
    server.kill();
    await stopped;
  }

  async remove() {
    await this.stop();
    rmSync(this.folder, { recursive: true, force: true });
  }
}
