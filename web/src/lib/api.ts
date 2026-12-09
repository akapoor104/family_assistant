// The server's JSON API (schemas/api.openapi.yaml). State-changing requests
// carry the session's cross-site token from `GET /api/me`.

export class ApiError extends Error {
	constructor(
		readonly status: number,
		readonly code: string
	) {
		super(code);
	}
}

let csrf: Promise<string> | null = null;

async function send(path: string, init: RequestInit = {}): Promise<unknown> {
	const resp = await fetch(path, { credentials: 'same-origin', ...init });
	const body = await resp.json().catch(() => null);
	if (!resp.ok) {
		const code = body && typeof body.error === 'string' ? body.error : 'internal';
		throw new ApiError(resp.status, code);
	}
	return body;
}

/** `GET` a JSON resource. */
export function getJson<T>(path: string): Promise<T> {
	return send(path) as Promise<T>;
}

export interface NameRef {
	id: string;
	name: string;
}

export interface Me {
	member: { id: string; name: string; role: 'admin' | 'adult' | 'child'; mode: string };
	csrf_token: string;
	/** The households the member belongs to. */
	households?: NameRef[];
	/** The children the member is a guardian of. */
	children?: NameRef[];
	/** Signed in with a PIN on an enrolled device. */
	pin_session?: boolean;
	/** ...and that device is shared: keep no offline copy. */
	shared_device?: boolean;
}

let me: Promise<Me> | null = null;

/** The signed-in member, fetched once. */
export function getMe(): Promise<Me> {
	me ??= getJson<Me>('/api/me');
	me.catch(() => (me = null));
	return me;
}

/** `POST` JSON with the cross-site token. */
export async function postJson<T>(path: string, body: unknown = {}): Promise<T> {
	csrf ??= getMe().then((m) => m.csrf_token);
	csrf.catch(() => (csrf = null));
	const token = await csrf;
	return send(path, {
		method: 'POST',
		headers: { 'content-type': 'application/json', 'x-csrf-token': token },
		body: JSON.stringify(body)
	}) as Promise<T>;
}

/** `PUT` JSON with the cross-site token. */
export async function putJson<T>(path: string, body: unknown = {}): Promise<T> {
	csrf ??= getMe().then((m) => m.csrf_token);
	csrf.catch(() => (csrf = null));
	const token = await csrf;
	return send(path, {
		method: 'PUT',
		headers: { 'content-type': 'application/json', 'x-csrf-token': token },
		body: JSON.stringify(body)
	}) as Promise<T>;
}

/** `DELETE` with the cross-site token. */
export async function deleteJson<T>(path: string): Promise<T> {
	csrf ??= getMe().then((m) => m.csrf_token);
	csrf.catch(() => (csrf = null));
	const token = await csrf;
	return send(path, { method: 'DELETE', headers: { 'x-csrf-token': token } }) as Promise<T>;
}

/**
 * `POST` and keep the answer as a file to save (a member's data export). The
 * name comes from `Content-Disposition`.
 */
export async function postDownload(
	path: string,
	body: unknown = {}
): Promise<{ blob: Blob; filename: string }> {
	csrf ??= getMe().then((m) => m.csrf_token);
	csrf.catch(() => (csrf = null));
	const token = await csrf;
	const resp = await fetch(path, {
		method: 'POST',
		credentials: 'same-origin',
		headers: { 'content-type': 'application/json', 'x-csrf-token': token },
		body: JSON.stringify(body)
	});
	if (!resp.ok) {
		const err = await resp.json().catch(() => null);
		throw new ApiError(resp.status, err && typeof err.error === 'string' ? err.error : 'internal');
	}
	const named = /filename="([^"]+)"/.exec(resp.headers.get('content-disposition') ?? '');
	return { blob: await resp.blob(), filename: named?.[1] ?? 'member-data.tar' };
}

/**
 * `POST` JSON with no session: for PIN sign-in, which starts the session.
 * The server still checks the request's origin.
 */
export function postAnon<T>(path: string, body: unknown = {}): Promise<T> {
	return send(path, {
		method: 'POST',
		headers: { 'content-type': 'application/json' },
		body: JSON.stringify(body)
	}) as Promise<T>;
}

/** `POST` a multipart form with the cross-site token. */
export async function postForm<T>(path: string, form: FormData): Promise<T> {
	csrf ??= getMe().then((m) => m.csrf_token);
	csrf.catch(() => (csrf = null));
	const token = await csrf;
	return send(path, { method: 'POST', headers: { 'x-csrf-token': token }, body: form }) as Promise<T>;
}

/** `POST` raw bytes (a recording) with the cross-site token; the answer is JSON. */
export async function postBlob<T>(path: string, blob: Blob): Promise<T> {
	csrf ??= getMe().then((m) => m.csrf_token);
	csrf.catch(() => (csrf = null));
	const token = await csrf;
	return send(path, {
		method: 'POST',
		headers: { 'content-type': blob.type, 'x-csrf-token': token },
		body: blob
	}) as Promise<T>;
}

/** Forgets the cached member and token (tests, sign-out). */
export function resetApi() {
	me = null;
	csrf = null;
}

/** Words for an error code, for people rather than developers. */
export function explain(e: unknown): string {
	if (!(e instanceof ApiError)) return 'Could not reach the server. Please try again.';
	switch (e.code) {
		case 'unauthorized':
			return 'Please sign in again.';
		case 'not_found':
			return 'This is not available.';
		case 'invalid':
			return 'Please check what you entered.';
		case 'forbidden':
		case 'not_admin':
			return 'You cannot do that.';
		case 'plugin_suspended':
			return 'This has been paused by the system. An admin has been told.';
		case 'plugin_timeout':
			return 'That took too long. Please try again.';
		case 'too_large':
			return 'That file is too big. The limit is 20 MB.';
		case 'unsupported_type':
			return 'Only photos, PDF and plain text files can be attached.';
		case 'conflict':
			return 'That could not be done right now.';
		case 'invalid_pin':
			return 'That PIN is not right. Please try again.';
		case 'locked':
			return 'This profile is locked after too many wrong PINs. A parent can unlock it.';
		case 'rate_limited':
			return 'Too many tries. Please wait a minute.';
		case 'guardian_only':
			return 'Only a parent of this child can do that.';
		case 'pin_not_allowed':
			return 'An admin has not allowed a PIN for you yet.';
		case 'adults_only':
			return 'This is for adults.';
		case 'recent_sign_in_required':
		case 'google_sign_in_required':
			return 'Please sign in with Google again, then try once more.';
		case 'google_unavailable':
			return 'Google could not be reached. Nothing was changed; please try again.';
		case 'not_eligible':
			return 'This cannot be turned on for that person.';
		case 'last_admin':
			return 'There must always be at least one admin.';
		case 'last_guardian':
			return 'A child needs at least one parent linked.';
		default:
			return 'Something went wrong. Please try again.';
	}
}

export interface PluginView {
	id: string;
	title: string;
	hide_in?: string[];
}

export interface PluginInfo {
	id: string;
	name: string;
	version: string;
	family: string;
	scope: 'member' | 'household' | 'both';
	description: string;
	/** Where it is on for the viewer: their own id and households. */
	subjects?: string[];
	views: PluginView[];
}

/** The plugins the viewer may use. */
export async function listPlugins(): Promise<PluginInfo[]> {
	return (await getJson<{ plugins: PluginInfo[] }>('/api/plugins')).plugins;
}

/** The URL of a plugin screen; `subject` opens someone else's data (Family view). */
export function pluginHref(
	plugin: string,
	view: string,
	params?: Record<string, unknown>,
	subject?: string
): string {
	const base = `/p/${encodeURIComponent(plugin)}/${encodeURIComponent(view)}`;
	const query: string[] = [];
	if (params && Object.keys(params).length) {
		query.push(`params=${encodeURIComponent(JSON.stringify(params))}`);
	}
	if (subject) query.push(`subject=${encodeURIComponent(subject)}`);
	return query.length ? `${base}?${query.join('&')}` : base;
}
