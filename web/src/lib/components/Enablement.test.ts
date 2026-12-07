import { fireEvent, render, screen } from '@testing-library/svelte';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { ME, fakeFetch } from '#lib/test-fetch.ts';
import Enablement from './Enablement.svelte';

afterEach(() => vi.unstubAllGlobals());

const plugin = (id: string, extra = {}) => ({
	id,
	name: id === 'notes' ? 'Notes' : 'Home care',
	family: 'x',
	description: 'd',
	...extra
});

function entries(on: boolean) {
	return [
		{
			id: 'm_ana',
			kind: 'member',
			name: 'Ana',
			relation: 'self',
			can_change: true,
			plugins: [plugin('notes', { on })]
		},
		{
			id: 'm_kid',
			kind: 'member',
			name: 'Kit',
			relation: 'child',
			can_change: true,
			plugins: [plugin('notes', { on: false })]
		},
		{
			id: 'h_home',
			kind: 'household',
			name: 'Home',
			relation: 'household',
			can_change: true,
			plugins: [plugin('home-care', { on: false })]
		}
	];
}

describe('Enablement', () => {
	it('turns a plugin on for a child', async () => {
		const calls = fakeFetch({
			'GET /api/me': ME,
			'GET /api/enablement': { body: { subjects: entries(false) } },
			'GET /api/admin/availability': { status: 403, body: { error: 'not_admin' } },
			'PUT /api/enablement/notes': { body: { on: true } }
		});
		render(Enablement);
		await fireEvent.click(await screen.findByRole('checkbox', { name: 'Notes, For Kit' }));
		await vi.waitFor(() => {
			const put = calls.find((c) => c.method === 'PUT');
			expect(put?.body).toEqual({ subject: 'm_kid', on: true });
			expect(put?.headers['x-csrf-token']).toBe('tok');
		});
		expect(screen.queryByRole('heading', { name: 'Available to the family' })).toBeNull();
	});

	it('asks keep or delete before turning off', async () => {
		let on = true;
		const calls = fakeFetch({
			'GET /api/me': ME,
			'GET /api/enablement': () => ({ body: { subjects: entries(on) } }),
			'GET /api/admin/availability': { status: 403, body: { error: 'not_admin' } },
			'PUT /api/enablement/notes': () => {
				on = false;
				return { body: { on: false } };
			}
		});
		render(Enablement);
		await fireEvent.click(await screen.findByRole('checkbox', { name: 'Notes, For me' }));
		expect(calls.some((c) => c.method === 'PUT')).toBe(false);
		await fireEvent.click(screen.getByRole('button', { name: 'Turn off and delete my data' }));
		await vi.waitFor(() =>
			expect(calls.find((c) => c.method === 'PUT')?.body).toEqual({
				subject: 'm_ana',
				on: false,
				data: 'delete'
			})
		);
	});

	it('lets an admin make a plugin available', async () => {
		let available = false;
		const calls = fakeFetch({
			'GET /api/me': ME,
			'GET /api/enablement': { body: { subjects: [] } },
			'GET /api/admin/availability': () => ({
				body: { plugins: [plugin('notes', { available, enabled_count: 0 })] }
			}),
			'PUT /api/admin/availability/notes': () => {
				available = true;
				return { body: {} };
			}
		});
		render(Enablement);
		await fireEvent.click(
			await screen.findByRole('checkbox', { name: 'Notes, available to the family' })
		);
		await vi.waitFor(() =>
			expect(calls.find((c) => c.method === 'PUT')?.body).toEqual({ available: true })
		);
	});
});
