// Fake outside services for the end-to-end suite: one small HTTP server.
// Never a live service (CLAUDE.md). Routes, by prefix:
//
//   /idp/...      OpenID Connect identity provider (the sign-in)
//   /google/...   Google consent, token and revoke endpoints
//   /calendar/..., /tasks/...   Google Calendar and Tasks REST APIs (recorded)
//   /local/v1/... local language model (OpenAI-compatible)
//   /speech/v1/.. speech server (OpenAI-compatible transcription)
//   /jev/...      Jev decision model
//   /cloud/...    cloud language model (Anthropic Messages shape)
//   /__control/.. the suite's own controls and the record of what was received

import { createHash, generateKeyPairSync, sign } from 'node:crypto';
import { createServer, type IncomingMessage, type ServerResponse } from 'node:http';
import { CLIENT_ID, CLIENT_SECRET, CLOCK_URL, FAKES_PORT, FAKES_URL } from './ports.ts';

export interface Call {
	target: string;
	method: string;
	path: string;
	body: unknown;
	/** Fake-clock time is not known here; the order is what matters. */
	n: number;
}

/** What the fakes do, changed by the tests through `/__control/set`. */
export interface Behaviour {
	/** The local model answers (false: it is down). */
	localUp: boolean;
	/** What the speech server hears. */
	transcript: string;
	/** Input tokens the fake Jev reports using on each call. */
	jevInputTokens: number;
	/** Input tokens the fake cloud model reports using on each call. */
	cloudInputTokens: number;
	/** Text the fake cloud model answers with. */
	cloudText: string;
	/** Web sources the fake cloud model cites, as `[url, title]`. */
	cloudSources: [string, string][];
	/** Scope Google says was granted. */
	googleScope: string;
}

const defaults = (): Behaviour => ({
	localUp: true,
	transcript: 'remind me about my eye appointment on the 14th',
	jevInputTokens: 50,
	cloudInputTokens: 100,
	cloudText: 'No answer.',
	cloudSources: [],
	googleScope: 'https://www.googleapis.com/auth/calendar.events'
});

export interface Fakes {
	close: () => Promise<void>;
}

const b64u = (b: Buffer | string) => Buffer.from(b).toString('base64url');

async function readBody(req: IncomingMessage): Promise<string> {
	const chunks: Buffer[] = [];
	for await (const c of req) chunks.push(c as Buffer);
	return Buffer.concat(chunks).toString('utf8');
}

function json(res: ServerResponse, status: number, body: unknown) {
	res.writeHead(status, { 'content-type': 'application/json' });
	res.end(JSON.stringify(body));
}

function html(res: ServerResponse, body: string) {
	res.writeHead(200, { 'content-type': 'text/html; charset=utf-8' });
	res.end(body);
}

function redirect(res: ServerResponse, to: string) {
	res.writeHead(302, { location: to });
	res.end();
}

const escapeHtml = (s: string) =>
	s.replace(/[&<>"']/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' })[c]!);

/** The fake time, from the test server's clock (tokens must be fresh by that clock). */
async function fakeNow(): Promise<number> {
	const r = await fetch(`${CLOCK_URL}/now`);
	const { now } = (await r.json()) as { now: string };
	return Math.floor(Date.parse(now) / 1000);
}

export async function startFakes(): Promise<Fakes> {
	const { privateKey, publicKey } = generateKeyPairSync('rsa', { modulusLength: 2048 });
	const jwk = publicKey.export({ format: 'jwk' });
	const KID = 'e2e-key-1';
	const issuer = `${FAKES_URL}/idp`;

	let behaviour = defaults();
	let calls: Call[] = [];
	let n = 0;
	/** Accounts the sign-in page offers, set by the seeding step. */
	let accounts: { email: string; name: string }[] = [];
	const grants = new Map<string, { nonce: string; challenge: string; redirectUri: string; state: string; email?: string }>();
	let codes = 0;
	let googleEventIds = 0;
	let googleTaskIds = 0;

	const record = (target: string, req: IncomingMessage, path: string, body: unknown) =>
		calls.push({ target, method: req.method ?? 'GET', path, body, n: n++ });

	const server = createServer(async (req, res) => {
		try {
			const url = new URL(req.url ?? '/', FAKES_URL);
			const path = url.pathname;
			const raw = req.method === 'GET' || req.method === 'HEAD' ? '' : await readBody(req);
			const parsedJson = (): unknown => {
				try {
					return raw ? JSON.parse(raw) : null;
				} catch {
					return raw;
				}
			};

			// ---- the suite's controls -------------------------------------
			if (path === '/__control/calls') {
				const target = url.searchParams.get('target');
				return json(res, 200, calls.filter((c) => !target || c.target === target));
			}
			if (path === '/__control/reset') {
				calls = [];
				behaviour = defaults();
				return json(res, 200, {});
			}
			if (path === '/__control/set') {
				behaviour = { ...behaviour, ...(parsedJson() as Partial<Behaviour>) };
				return json(res, 200, behaviour);
			}
			if (path === '/__control/accounts') {
				accounts = parsedJson() as typeof accounts;
				return json(res, 200, {});
			}
			if (path === '/__control/health') return json(res, 200, { ok: true });

			// ---- identity provider ----------------------------------------
			if (path === '/idp/.well-known/openid-configuration') {
				return json(res, 200, {
					issuer,
					authorization_endpoint: `${issuer}/authorize`,
					token_endpoint: `${issuer}/token`,
					jwks_uri: `${issuer}/jwks`
				});
			}
			if (path === '/idp/jwks') {
				return json(res, 200, { keys: [{ ...jwk, use: 'sig', alg: 'RS256', kid: KID }] });
			}
			if (path === '/idp/authorize') {
				const p = url.searchParams;
				if (p.get('client_id') !== CLIENT_ID || p.get('code_challenge_method') !== 'S256') {
					return json(res, 400, { error: 'invalid_request' });
				}
				const txn = `txn-${++codes}`;
				grants.set(txn, {
					nonce: p.get('nonce') ?? '',
					challenge: p.get('code_challenge') ?? '',
					redirectUri: p.get('redirect_uri') ?? '',
					state: p.get('state') ?? '',
					email: p.get('as') ?? undefined
				});
				// The suite's API client names the account up front; a browser picks one.
				const as = p.get('as');
				if (as) return redirect(res, `${issuer}/pick?txn=${txn}&email=${encodeURIComponent(as)}`);
				const rows = [...accounts]
					.map(
						(a) =>
							`<li><a href="${issuer}/pick?txn=${txn}&email=${encodeURIComponent(a.email)}">${escapeHtml(a.name)}<br><small>${escapeHtml(a.email)}</small></a></li>`
					)
					.join('');
				return html(
					res,
					`<!doctype html><title>Fake identity provider</title><h1>Choose an account</h1><p>This is a test identity provider.</p><ul>${rows}</ul>`
				);
			}
			if (path === '/idp/pick') {
				const g = grants.get(url.searchParams.get('txn') ?? '');
				if (!g) return json(res, 400, { error: 'unknown transaction' });
				g.email = url.searchParams.get('email') ?? undefined;
				const code = `code-${++codes}`;
				grants.set(code, g);
				const back = new URL(g.redirectUri);
				back.searchParams.set('code', code);
				back.searchParams.set('state', g.state);
				return redirect(res, back.toString());
			}
			if (path === '/idp/token') {
				const f = new URLSearchParams(raw);
				const g = grants.get(f.get('code') ?? '');
				grants.delete(f.get('code') ?? '');
				const challenge = createHash('sha256')
					.update(f.get('code_verifier') ?? '')
					.digest('base64url');
				if (
					!g?.email ||
					f.get('client_id') !== CLIENT_ID ||
					f.get('client_secret') !== CLIENT_SECRET ||
					g.challenge !== challenge ||
					g.redirectUri !== f.get('redirect_uri')
				) {
					return json(res, 400, { error: 'invalid_grant' });
				}
				const now = await fakeNow();
				const header = b64u(JSON.stringify({ alg: 'RS256', typ: 'JWT', kid: KID }));
				const claims = b64u(
					JSON.stringify({
						iss: issuer,
						aud: CLIENT_ID,
						azp: CLIENT_ID,
						sub: `e2e-sub-${g.email.toLowerCase()}`,
						email: g.email,
						email_verified: true,
						nonce: g.nonce,
						iat: now,
						exp: now + 3600
					})
				);
				const sig = sign('RSA-SHA256', Buffer.from(`${header}.${claims}`), privateKey).toString('base64url');
				return json(res, 200, {
					access_token: 'unused',
					token_type: 'Bearer',
					expires_in: 3600,
					id_token: `${header}.${claims}.${sig}`
				});
			}

			// ---- Google consent, token, revoke -----------------------------
			if (path === '/google/auth') {
				// The member agrees at once; Google sends the browser back with a code.
				const back = new URL(url.searchParams.get('redirect_uri') ?? '');
				back.searchParams.set('code', `gcode-${++codes}`);
				back.searchParams.set('state', url.searchParams.get('state') ?? '');
				record('google', req, `${path}?scope=${url.searchParams.get('scope')}`, null);
				return redirect(res, back.toString());
			}
			if (path === '/google/token') {
				const f = Object.fromEntries(new URLSearchParams(raw));
				record('google', req, path, { grant_type: f.grant_type });
				if (f.grant_type === 'authorization_code') {
					return json(res, 200, {
						access_token: 'e2e-access',
						refresh_token: 'e2e-refresh',
						expires_in: 3599,
						scope: behaviour.googleScope
					});
				}
				return json(res, 200, { access_token: 'e2e-access-refreshed', expires_in: 3599 });
			}
			if (path === '/google/revoke') {
				record('google', req, path, null);
				return json(res, 200, {});
			}
			// ---- Google Calendar and Tasks ---------------------------------
			if (path.startsWith('/calendar/v3/') || path.startsWith('/tasks/v1/')) {
				const body = parsedJson();
				record('google', req, path, body);
				if (req.method === 'DELETE') {
					res.writeHead(204);
					return res.end();
				}
				const id = path.split('/').pop()!;
				const isCollection = id === 'events' || id === 'tasks';
				return json(res, 200, {
					id: isCollection ? `${path.includes('calendar') ? 'ev' : 'gt'}${path.includes('calendar') ? ++googleEventIds : ++googleTaskIds}` : id
				});
			}

			// ---- local model, speech, Jev, cloud ----------------------------
			if (path === '/local/v1/chat/completions') {
				const body = parsedJson() as { messages?: { content: string }[] };
				record('local', req, path, body);
				if (!behaviour.localUp) return json(res, 503, { error: 'down' });
				// A routing question lists the helpers; "none" is always a valid answer.
				return json(res, 200, {
					choices: [{ message: { content: 'none' } }],
					usage: { prompt_tokens: 20, completion_tokens: 1 }
				});
			}
			if (path === '/speech/v1/audio/transcriptions') {
				record('speech', req, path, { bytes: raw.length });
				return json(res, 200, { text: behaviour.transcript });
			}
			if (path === '/speech/v1/models' || path === '/speech/health') return json(res, 200, { ok: true });
			if (path === '/jev/v1/systemone') {
				const body = parsedJson() as { questions?: { q?: { criteria?: Record<string, null> } } };
				record('jev', req, path, body);
				const options = Object.keys(body.questions?.q?.criteria ?? {});
				return json(res, 200, {
					answers: { q: { choice: options[0] ?? 'none' } },
					usage: { input_tokens: behaviour.jevInputTokens, output_tokens: 0 }
				});
			}
			if (path === '/cloud/v1/messages') {
				const body = parsedJson();
				record('cloud', req, path, body);
				const content: unknown[] = [];
				if (behaviour.cloudSources.length > 0) {
					content.push({
						type: 'web_search_tool_result',
						content: behaviour.cloudSources.map(([u, t]) => ({ type: 'web_search_result', url: u, title: t }))
					});
				}
				content.push({ type: 'text', text: behaviour.cloudText });
				return json(res, 200, {
					content,
					stop_reason: 'end_turn',
					usage: {
						input_tokens: behaviour.cloudInputTokens,
						output_tokens: 10,
						server_tool_use: { web_search_requests: behaviour.cloudSources.length > 0 ? 1 : 0 }
					}
				});
			}

			json(res, 404, { error: 'not a fake route', path });
		} catch (e) {
			json(res, 500, { error: String(e) });
		}
	});

	await new Promise<void>((resolve) => server.listen(FAKES_PORT, '127.0.0.1', resolve));
	return { close: () => new Promise<void>((r) => server.close(() => r())) };
}
