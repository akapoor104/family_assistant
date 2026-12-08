// A fake `fetch` for component tests: answers by method and path, records
// every request.
import { vi } from 'vitest';
import { resetApi } from './api.ts';

export interface Call {
	method: string;
	path: string;
	body: unknown;
	headers: Record<string, string>;
}

type Answer = { status?: number; body: unknown } | ((call: Call) => { status?: number; body: unknown });

export function fakeFetch(routes: Record<string, Answer>) {
	resetApi();
	const calls: Call[] = [];
	const fn = vi.fn(async (input: RequestInfo | URL, init: RequestInit = {}) => {
		const url = new URL(String(input), 'http://localhost');
		const call: Call = {
			method: init.method ?? 'GET',
			path: url.pathname + url.search,
			body:
				init.body instanceof FormData
					? Object.fromEntries(init.body.entries())
					: init.body instanceof Blob
						? { blob: true, type: init.body.type, size: init.body.size }
						: init.body
						? JSON.parse(String(init.body))
						: undefined,
			headers: (init.headers as Record<string, string>) ?? {}
		};
		calls.push(call);
		const key = `${call.method} ${url.pathname}`;
		const route = routes[key] ?? { status: 404, body: { error: 'not_found' } };
		const answer = typeof route === 'function' ? route(call) : route;
		return new Response(JSON.stringify(answer.body), {
			status: answer.status ?? 200,
			headers: { 'content-type': 'application/json' }
		});
	});
	vi.stubGlobal('fetch', fn);
	return calls;
}

export const ME = {
	status: 200,
	body: { member: { id: 'm_ana', name: 'Ana', role: 'admin', mode: 'standard' }, csrf_token: 'tok' }
};
