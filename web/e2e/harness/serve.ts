// Starts the whole end-to-end stack and keeps it running until stopped:
//
//   1. the fakes (identity provider, Google, models, speech),
//   2. the real fa-server router, store and wasm plugins, as the test-only
//      example binary `e2e_server` with a fake clock,
//   3. the synthetic family, seeded through the server's own API.
//
// Playwright starts this as its `webServer` and waits for `/__control/ready`.
// Run by hand with `node --experimental-strip-types harness/serve.ts` (Node 24
// needs no flag) after `web/e2e/build.sh`.

import { spawn } from 'node:child_process';
import { cpSync, existsSync, mkdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { createServer } from 'node:http';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { startFakes } from './fakes.ts';
import {
	CLIENT_ID,
	CLIENT_SECRET,
	CLOCK_PORT,
	FAKES_URL,
	SERVER_PORT,
	SERVER_URL,
	START,
	TIMEZONE
} from './ports.ts';
import { PEOPLE, PLUGINS, pluginVersion, seedFamily } from './seed.ts';

const here = dirname(fileURLToPath(import.meta.url));
export const ROOT = resolve(here, '../../..');
export const RUN_DIR = resolve(here, '../.run');
const READY_PORT = Number(process.env.FA_E2E_READY_PORT ?? SERVER_PORT + 3);

rmSync(RUN_DIR, { recursive: true, force: true });
const dataDir = join(RUN_DIR, 'data');
mkdirSync(join(dataDir, 'plugins'), { recursive: true });

// The master key: 32 random bytes, mode 600, outside the data folder.
const keyFile = join(RUN_DIR, 'master.key');
writeFileSync(keyFile, Buffer.from(crypto.getRandomValues(new Uint8Array(32))), { mode: 0o600 });

// Install the built plugins, as an admin would drop them in the plugins folder.
for (const id of PLUGINS) {
	const dir = join(dataDir, 'plugins', id, pluginVersion(id));
	mkdirSync(dir, { recursive: true });
	const src = join(ROOT, 'plugins', id);
	cpSync(join(src, 'manifest.toml'), join(dir, 'manifest.toml'));
	if (existsSync(join(src, 'assets'))) cpSync(join(src, 'assets'), join(dir, 'assets'), { recursive: true });
	const wasm = join(ROOT, 'target/e2e-plugins/wasm32-wasip2/release', `fa_plugin_${id.replaceAll('-', '_')}.wasm`);
	if (!existsSync(wasm)) throw new Error(`${wasm} is missing: run web/e2e/build.sh first`);
	cpSync(wasm, join(dir, 'plugin.wasm'));
}

// The price pack with a reviewer named, so hosted steps may run (scenario 6).
// The figures are the shipped pack's; only the review stamp is the test's.
const pack = JSON.parse(readFileSync(join(ROOT, 'crates/fa-gateway/data/pricing.json'), 'utf8'));
pack.reviewer = 'E2E test reviewer (not a real review)';
pack.reviewed_on = START.slice(0, 10);
const pricingFile = join(RUN_DIR, 'pricing.json');
writeFileSync(pricingFile, JSON.stringify(pack, null, 2));

const fakes = await startFakes();

const binary = join(ROOT, 'target/debug/examples/e2e_server');
if (!existsSync(binary)) throw new Error(`${binary} is missing: run web/e2e/build.sh first`);
const server = spawn(binary, [], {
	stdio: ['ignore', 'inherit', 'inherit'],
	env: {
		PATH: process.env.PATH ?? '',
		RUST_LOG: process.env.RUST_LOG ?? 'warn,fa_server=info',
		FA_PUBLIC_URL: SERVER_URL,
		FA_LISTEN: `127.0.0.1:${SERVER_PORT}`,
		FA_DATA_DIR: dataDir,
		FA_MASTER_KEY_FILE: keyFile,
		FA_WEB_DIR: join(ROOT, 'web/build'),
		FA_TIMEZONE: TIMEZONE,
		FA_ADMIN_EMAIL: PEOPLE.alex.email,
		FA_ADMIN_NAME: PEOPLE.alex.name,
		FA_CLIENT_IP_HEADER: 'x-e2e-client',
		FA_GOOGLE_CLIENT_ID: CLIENT_ID,
		FA_GOOGLE_CLIENT_SECRET: CLIENT_SECRET,
		FA_OIDC_ISSUER: `${FAKES_URL}/idp`,
		FA_GOOGLE_AUTH_URL: `${FAKES_URL}/google/auth`,
		FA_GOOGLE_TOKEN_URL: `${FAKES_URL}/google/token`,
		FA_GOOGLE_REVOKE_URL: `${FAKES_URL}/google/revoke`,
		FA_GOOGLE_API_URL: FAKES_URL,
		FA_LOCAL_MODEL_URL: `${FAKES_URL}/local/v1`,
		FA_LOCAL_MODEL: 'e2e-local',
		FA_SPEECH_URL: `${FAKES_URL}/speech/v1`,
		FA_JEV_API_KEY: 'e2e-jev-key',
		FA_JEV_URL: `${FAKES_URL}/jev`,
		FA_CLOUD_API_KEY: 'e2e-cloud-key',
		FA_CLOUD_PROVIDER: 'anthropic',
		FA_CLOUD_MODEL: 'claude-sonnet-5-5',
		FA_CLOUD_URL: `${FAKES_URL}/cloud`,
		FA_AI_BUDGET_USD: '1',
		FA_AI_RESEARCH_USD: '0.5',
		FA_AI_PRICING_FILE: pricingFile,
		FA_E2E_START: START,
		FA_E2E_CONTROL: `127.0.0.1:${CLOCK_PORT}`
	}
});

let stopping = false;
const stop = async (code = 0) => {
	if (stopping) return;
	stopping = true;
	server.kill('SIGINT');
	await fakes.close();
	process.exit(code);
};
process.on('SIGINT', () => void stop());
process.on('SIGTERM', () => void stop());
server.on('exit', (code) => {
	if (!stopping) {
		console.error(`e2e_server exited early (${code})`);
		void stop(1);
	}
});

// Wait for the server's health route; bounded, no sleeps in the tests.
let healthy = false;
for (let i = 0; i < 300 && !healthy; i++) {
	try {
		healthy = (await fetch(`${SERVER_URL}/api/health`)).ok;
	} catch {
		await new Promise((r) => setTimeout(r, 200));
	}
}
if (!healthy) {
	console.error('e2e_server did not become healthy');
	await stop(1);
}

// The sign-in page offers these accounts; the suite never types a password.
const people = Object.values(PEOPLE).filter((p) => 'email' in p) as { name: string; email: string }[];
await fetch(`${FAKES_URL}/__control/accounts`, {
	method: 'POST',
	body: JSON.stringify(people.map((p) => ({ name: p.name, email: p.email })))
});

const family = await seedFamily();
writeFileSync(join(RUN_DIR, 'family.json'), JSON.stringify(family, null, 2));

// Ready: Playwright's webServer polls this.
createServer((_req, res) => {
	res.writeHead(200);
	res.end('ready');
}).listen(READY_PORT, '127.0.0.1', () => console.log(`e2e stack ready (family seeded, ${SERVER_URL})`));
