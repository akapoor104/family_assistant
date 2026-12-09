// A small API client for seeding and for checks outside the browser. It signs
// in the way a browser does: through the fake identity provider, with a
// cookie jar, then sends the CSRF token and origin the server requires.

import { SERVER_URL } from './ports.ts';

export interface Reply<T = any> {
	status: number;
	body: T;
}

let clients = 0;

export class Client {
	/** Names this client to the server's login rate limiter (`FA_CLIENT_IP_HEADER`). */
	private id = `seed-${process.pid}-${++clients}`;
	private jar = new Map<string, string>();
	csrf = '';
	/** The signed-in member, from `/api/me`. */
	me: any = null;

	readonly base: string;

	constructor(base: string = SERVER_URL) {
		this.base = base;
	}

	private cookieHeader(origin: string): string {
		return [...this.jar.entries()]
			.filter(([k]) => k.startsWith(`${origin}|`))
			.map(([k, v]) => `${k.split('|')[1]}=${v}`)
			.join('; ');
	}

	private store(origin: string, res: Response) {
		for (const line of res.headers.getSetCookie()) {
			const [pair, ...attrs] = line.split(';');
			const eq = pair.indexOf('=');
			const name = pair.slice(0, eq).trim();
			const value = pair.slice(eq + 1).trim();
			const expired = attrs.some((a) => /^\s*max-age=0\s*$/i.test(a)) || value === '';
			if (expired) this.jar.delete(`${origin}|${name}`);
			else this.jar.set(`${origin}|${name}`, value);
		}
	}

	/** Follows redirects by hand so each hop sends its own origin's cookies. */
	private async follow(start: string, rewrite?: (url: string) => string): Promise<Response> {
		let url = start;
		for (let hops = 0; hops < 12; hops++) {
			const origin = new URL(url).origin;
			const res = await fetch(url, { redirect: 'manual', headers: { cookie: this.cookieHeader(origin), 'x-e2e-client': this.id } });
			this.store(origin, res);
			const loc = res.headers.get('location');
			if (res.status >= 300 && res.status < 400 && loc) {
				url = new URL(loc, url).toString();
				if (rewrite) url = rewrite(url);
				continue;
			}
			return res;
		}
		throw new Error('too many redirects');
	}

	/** Signs in as `email` through the fake identity provider. */
	async signIn(email: string): Promise<this> {
		const res = await this.follow(`${this.base}/auth/google/start`, (u) =>
			new URL(u).pathname === '/idp/authorize' ? `${u}&as=${encodeURIComponent(email)}` : u
		);
		void res;
		const me = await this.get('/api/me');
		if (me.status !== 200) throw new Error(`sign-in as ${email} failed: ${me.status} ${JSON.stringify(me.body)}`);
		this.me = me.body.member;
		this.csrf = me.body.csrf_token;
		return this;
	}

	/** Signs in with a PIN: needs this client's device cookie, set by `enrol`. */
	async pinSignIn(memberId: string, pin: string): Promise<Reply> {
		const r = await this.send('POST', '/api/pin/login', { member_id: memberId, pin });
		if (r.status === 200) {
			const me = await this.get('/api/me');
			this.me = me.body.member;
			this.csrf = me.body.csrf_token;
		}
		return r;
	}

	async send(method: string, path: string, body?: unknown): Promise<Reply> {
		const origin = new URL(this.base).origin;
		const res = await fetch(`${this.base}${path}`, {
			method,
			redirect: 'manual',
			headers: {
				cookie: this.cookieHeader(origin),
				'x-e2e-client': this.id,
				...(method !== 'GET' ? { origin: this.base, 'x-csrf-token': this.csrf } : {}),
				...(body !== undefined ? { 'content-type': 'application/json' } : {})
			},
			body: body !== undefined ? JSON.stringify(body) : undefined
		});
		this.store(origin, res);
		const text = await res.text();
		let parsed: any = null;
		try {
			parsed = text ? JSON.parse(text) : null;
		} catch {
			parsed = text;
		}
		return { status: res.status, body: parsed };
	}

	get = (path: string) => this.send('GET', path);
	post = (path: string, body: unknown = {}) => this.send('POST', path, body);
	put = (path: string, body: unknown = {}) => this.send('PUT', path, body);
	del = (path: string) => this.send('DELETE', path);

	/** Like `send`, but a failure is an error with the answer in it. */
	async ok(method: string, path: string, body?: unknown): Promise<any> {
		const r = await this.send(method, path, body);
		if (r.status < 200 || r.status >= 300) {
			throw new Error(`${method} ${path} answered ${r.status}: ${JSON.stringify(r.body)}`);
		}
		return r.body;
	}
}
