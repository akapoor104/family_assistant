import { fireEvent, render, screen } from '@testing-library/svelte';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { ME, fakeFetch } from '#lib/test-fetch.ts';
import SignOut from './SignOut.svelte';

afterEach(() => {
	vi.unstubAllGlobals();
});

describe('SignOut', () => {
	it('drops the push registration, here and on the server, before signing out', async () => {
		const unsubscribe = vi.fn(async () => true);
		const sub = { endpoint: 'https://fcm.googleapis.com/x', unsubscribe };
		Object.defineProperty(navigator, 'serviceWorker', {
			configurable: true,
			value: { getRegistration: async () => ({ pushManager: { getSubscription: async () => sub } }) }
		});
		const calls = fakeFetch({
			'GET /api/me': ME,
			'POST /api/notifications/push/unsubscribe': { status: 200, body: {} },
			'POST /auth/logout': { status: 200, body: {} }
		});
		const done = vi.fn();
		render(SignOut, { onsignedout: done });
		await fireEvent.click(screen.getByRole('button', { name: /Sign out/ }));
		await vi.waitFor(() => expect(done).toHaveBeenCalled());
		const paths = calls.filter((c) => c.method === 'POST').map((c) => c.path);
		expect(paths).toEqual(['/api/notifications/push/unsubscribe', '/auth/logout']);
		expect(calls.find((c) => c.path.endsWith('/unsubscribe'))?.body).toEqual({
			endpoint: 'https://fcm.googleapis.com/x'
		});
		expect(unsubscribe).toHaveBeenCalled();
	});

	it('still signs out when there is no push registration', async () => {
		Object.defineProperty(navigator, 'serviceWorker', { configurable: true, value: undefined });
		fakeFetch({ 'GET /api/me': ME, 'POST /auth/logout': { status: 200, body: {} } });
		const done = vi.fn();
		render(SignOut, { onsignedout: done });
		await fireEvent.click(screen.getByRole('button', { name: /Sign out/ }));
		await vi.waitFor(() => expect(done).toHaveBeenCalled());
	});
});
