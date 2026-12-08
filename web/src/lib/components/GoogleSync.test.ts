import { fireEvent, render, screen } from '@testing-library/svelte';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { ME, fakeFetch } from '#lib/test-fetch.ts';
import GoogleSync from './GoogleSync.svelte';

afterEach(() => {
	vi.unstubAllGlobals();
});

const off = {
	available: true,
	can_connect: true,
	features: [
		{ name: 'calendar', connected: false, broken: false },
		{ name: 'tasks', connected: false, broken: false }
	],
	last_synced_at: null,
	retrying: false
};

describe('GoogleSync', () => {
	it('shows nothing when Google is not set up', async () => {
		fakeFetch({ 'GET /api/me': ME, 'GET /api/google': { body: { ...off, available: false } } });
		render(GoogleSync);
		await new Promise((r) => setTimeout(r, 20));
		expect(screen.queryByText(/Google Calendar/)).toBeNull();
	});

	it('asks Google only when the button is pressed, for that one feature', async () => {
		const calls = fakeFetch({
			'GET /api/me': ME,
			'GET /api/google': { body: off },
			'POST /api/google/connect': { body: { url: 'https://accounts.example/consent?state=x' } }
		});
		const go = vi.fn();
		render(GoogleSync, { go });
		const button = await screen.findByRole('button', { name: /Turn on Google Calendar/ });
		expect(go).not.toHaveBeenCalled();
		expect(calls.some((c) => c.method === 'POST')).toBe(false);
		await fireEvent.click(button);
		await vi.waitFor(() => expect(go).toHaveBeenCalledWith('https://accounts.example/consent?state=x'));
		expect(calls.find((c) => c.method === 'POST')?.body).toEqual({ features: ['calendar'] });
	});

	it('turns a feature off and says whether everything was removed', async () => {
		const on = {
			...off,
			features: [
				{ name: 'calendar', connected: true, broken: false },
				{ name: 'tasks', connected: false, broken: false }
			]
		};
		let state: unknown = on;
		const calls = fakeFetch({
			'GET /api/me': ME,
			'GET /api/google': () => ({ body: state }),
			'DELETE /api/google/calendar': () => {
				state = off;
				return { body: { cleaned: false } };
			}
		});
		render(GoogleSync);
		await fireEvent.click(await screen.findByRole('button', { name: /Turn off Google Calendar/ }));
		await screen.findByText(/could not be removed from Google/);
		expect(calls.some((c) => c.method === 'DELETE' && c.path === '/api/google/calendar')).toBe(true);
		await screen.findByRole('button', { name: /Turn on Google Calendar/ });
	});

	it('says a broken connection needs connecting again, and what came back from Google', async () => {
		fakeFetch({
			'GET /api/me': ME,
			'GET /api/google': {
				body: {
					...off,
					features: [
						{ name: 'calendar', connected: true, broken: true },
						{ name: 'tasks', connected: false, broken: false }
					]
				}
			}
		});
		render(GoogleSync, { search: '?google_error=cancelled' });
		await screen.findByText(/Needs connecting again/);
		expect(screen.getByRole('button', { name: /Connect again Google Calendar/ })).toBeTruthy();
		expect(screen.getByText('Nothing was connected.')).toBeTruthy();
	});

	it('leads a PIN session to Google sign-in instead of buttons', async () => {
		fakeFetch({ 'GET /api/me': ME, 'GET /api/google': { body: { ...off, can_connect: false } } });
		render(GoogleSync);
		await screen.findByRole('link', { name: /Sign in with Google/ });
		expect(screen.queryByRole('button', { name: /Turn on/ })).toBeNull();
	});
});
