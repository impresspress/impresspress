import { spawn, type ChildProcess } from 'node:child_process';
import { createHash, randomInt } from 'node:crypto';
import { mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { createServer } from 'node:net';
import { networkInterfaces, tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { createInterface } from 'node:readline';
import { fileURLToPath } from 'node:url';

const PROGRAM = process.env.IMPRESSPRESS
  ? resolve(process.env.IMPRESSPRESS)
  : fileURLToPath(new URL('../../../../../target/debug/impresspress', import.meta.url));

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

/**
 * A port that nobody uses now, and that no system gives to a program which asks
 * for any: those are higher. So it is still free when the site starts, and when it
 * starts again.
 */
async function freePort(): Promise<number> {
  for (;;) {
    const port = randomInt(20_000, 32_768);
    const server = createServer();
    const isFree = await new Promise<boolean>((tried) => {
      server.once('error', () => tried(false));
      server.listen(port, '0.0.0.0', () => tried(true));
    });
    if (!isFree) continue;
    await new Promise((closed) => server.close(closed));
    return port;
  }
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
   * second time it is at the address it had. `settings` are for this start.
   */
  start(fingerprint: string, settings: Record<string, string> = {}) {
    return this.run([], { IMPRESSPRESS__SITE__CODE_FINGERPRINT: fingerprint, ...settings });
  }

  /** Start the site as its owner does, with these `options`: the link it gives. */
  async startByHand(options: string[] = [], settings: Record<string, string> = {}) {
    await this.run(options, settings);
    // Its output is no terminal here, so the link is in a file.
    const file = join(this.folder, 'data/impresspress.db.link-to-the-key.txt');
    return readFileSync(file, 'utf8').trim();
  }

  private async run(options: string[], settings: Record<string, string>) {
    this.port ||= await freePort();
    const server = spawn(PROGRAM, ['site', ...options], {
      cwd: this.folder,
      env: {
        PATH: process.env.PATH,
        // For the test of an address in the network, too.
        IMPRESSPRESS_LISTEN: `0.0.0.0:${this.port}`,
        ...settings,
      },
      stdio: ['ignore', 'pipe', 'inherit'],
    });
    this.server = server;
    const log: string[] = [];
    await new Promise<void>((runs, reject) => {
      server.on('error', reject);
      server.on('exit', () => reject(new Error(`the site stopped:\n${log.join('\n')}`)));
      createInterface({ input: server.stdout }).on('line', (line) => {
        log.push(line);
        if (line === `Your site runs at ${this.address}`) runs();
      });
    });
  }

  /** Put something else in the place of the stored file with `content`. */
  damage(content: string) {
    const name = createHash('sha256').update(content).digest('hex');
    const files = readdirSync(this.folder, { recursive: true, encoding: 'utf8' });
    const stored = files.filter((file) => file.endsWith(name));
    if (stored.length !== 1) throw new Error(`${stored.length} files hold this`);
    writeFileSync(join(this.folder, stored[0]), 'garbage');
  }

  async stop() {
    const { server } = this;
    this.server = undefined;
    if (!server || server.exitCode !== null) return;
    server.removeAllListeners('exit');
    const stopped = new Promise((ended) => server.once('exit', ended));
    server.kill();
    await stopped;
  }

  async remove() {
    await this.stop();
    rmSync(this.folder, { recursive: true, force: true });
  }
}
