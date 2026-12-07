import { render, screen } from '@testing-library/svelte';
import { flushSync } from 'svelte';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { mode } from '#lib/mode.svelte.ts';
import { ME, fakeFetch } from '#lib/test-fetch.ts';
import Home from './+page.svelte';
import Settings from './settings/+page.svelte';

beforeEach(() => {
	fakeFetch({ 'GET /api/plugins': { body: { plugins: [] } } });
});

afterEach(() => {
	mode.set('standard');
	localStorage.clear();
	vi.unstubAllGlobals();
});

describe('Home', () => {
	it('shows full wording in Standard mode', async () => {
		render(Home);
		expect(screen.getByRole('heading', { level: 1, name: 'Home' })).toBeInTheDocument();
		expect(await screen.findByText(/No plugins are turned on yet/)).toBeInTheDocument();
	});

	it('links to each plugin\'s home view', async () => {
		fakeFetch({
			'GET /api/plugins': {
				body: {
					plugins: [
						{
							id: 'template',
							name: 'Notes',
							version: '0.1.0',
							family: 'examples',
							scope: 'member',
							description: 'Short notes.',
							views: [
								{ id: 'home', title: 'Notes' },
								{ id: 'note', title: 'Note' }
							]
						}
					]
				}
			}
		});
		render(Home);
		expect(await screen.findByRole('link', { name: 'Notes' })).toHaveAttribute('href', '/p/template/home');
	});

	it('shows simple wording in Kid and Senior modes', async () => {
		for (const m of ['kid', 'senior'] as const) {
			mode.set(m);
			const { unmount } = render(Home);
			expect(await screen.findByText('Nothing here yet.')).toBeInTheDocument();
			unmount();
		}
	});
});

describe('Settings', () => {
	it('changes and remembers the mode', async () => {
		render(Settings);
		screen.getByRole('radio', { name: 'Senior' }).click();
		flushSync();
		expect(mode.current).toBe('senior');
		expect(localStorage.getItem('fa.mode')).toBe('senior');

		mode.current = 'standard';
		mode.load();
		expect(mode.current).toBe('senior');
	});

	it('gives a child no mode picker, whatever their mode is called', async () => {
		fakeFetch({
			'GET /api/me': {
				body: { member: { id: 'm_kit', name: 'Kit', role: 'child', mode: 'standard' }, csrf_token: 'tok' }
			}
		});
		render(Settings);
		await vi.waitFor(() => expect(screen.queryByRole('radio', { name: 'Senior' })).toBeNull());
	});

	it('goes back to the earlier mode when the server refuses the change', async () => {
		const calls = fakeFetch({
			'GET /api/me': ME,
			'POST /api/members/m_ana/mode': { status: 403, body: { error: 'forbidden' } }
		});
		render(Settings);
		await screen.findByRole('radio', { name: 'Senior' });
		screen.getByRole('radio', { name: 'Senior' }).click();
		flushSync();
		await vi.waitFor(() => expect(calls.some((c) => c.path === '/api/members/m_ana/mode')).toBe(true));
		await vi.waitFor(() => expect(mode.current).toBe('standard'));
	});

	it('ignores an unknown saved mode', () => {
		localStorage.setItem('fa.mode', 'admin');
		mode.load();
		expect(mode.current).toBe('standard');
	});
});
