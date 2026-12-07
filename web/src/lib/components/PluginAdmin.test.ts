import { fireEvent, render, screen } from '@testing-library/svelte';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { ME, fakeFetch } from '#lib/test-fetch.ts';
import PluginAdmin from './PluginAdmin.svelte';

afterEach(() => vi.unstubAllGlobals());

const v = (version: string, state: string, extra = {}) => ({
	version,
	state,
	contract: '0.1',
	installed_at: '2027-01-01T09:00:00Z',
	...extra
});

describe('PluginAdmin', () => {
	it('is hidden from members who are not admins', async () => {
		const calls = fakeFetch({ 'GET /api/admin/plugins': { status: 403, body: { error: 'not_admin' } } });
		render(PluginAdmin);
		await vi.waitFor(() => expect(calls.length).toBe(1));
		await vi.waitFor(() => expect(screen.queryByRole('heading', { name: 'Plugins' })).toBeNull());
	});

	it('approves a pending version', async () => {
		let approved = false;
		const calls = fakeFetch({
			'GET /api/me': ME,
			'GET /api/admin/plugins': () => ({
				body: {
					plugins: [
						{
							id: 'template',
							name: 'Notes',
							live_version: approved ? '0.1.0' : null,
							state: approved ? 'active' : 'pending_approval',
							versions: [
								approved
									? v('0.1.0', 'active')
									: v('0.1.0', 'pending_approval', { new_permissions: ['service:store'] })
							]
						}
					]
				}
			}),
			'POST /api/admin/plugins/template/versions/0.1.0/approve': () => {
				approved = true;
				return { body: {} };
			}
		});
		render(PluginAdmin);
		expect(await screen.findByText(/asks for service:store/)).toBeInTheDocument();
		await fireEvent.click(screen.getByRole('button', { name: 'Approve 0.1.0' }));
		expect(await screen.findByText('0.1.0: Live')).toBeInTheDocument();
		expect(calls.some((c) => c.method === 'POST' && c.headers['x-csrf-token'] === 'tok')).toBe(true);
	});

	it('previews a rollback before doing it', async () => {
		const calls = fakeFetch({
			'GET /api/me': ME,
			'GET /api/admin/plugins': {
				body: {
					plugins: [
						{
							id: 'template',
							name: 'Notes',
							live_version: '0.2.0',
							state: 'active',
							versions: [v('0.2.0', 'active'), v('0.1.0', 'previous')]
						}
					]
				}
			},
			'GET /api/admin/plugins/template/rollback': {
				body: { plugin: 'template', from: '0.2.0', to: '0.1.0', records_lost: 3 }
			},
			'POST /api/admin/plugins/template/rollback': { body: {} }
		});
		render(PluginAdmin);
		await fireEvent.click(await screen.findByRole('button', { name: 'Roll back…' }));
		expect(await screen.findByText(/3 records saved since the upgrade will be lost/)).toBeInTheDocument();
		expect(calls.some((c) => c.method === 'POST')).toBe(false);
		await fireEvent.click(screen.getByRole('button', { name: 'Roll back to 0.1.0' }));
		await vi.waitFor(() =>
			expect(calls.some((c) => c.method === 'POST' && c.path === '/api/admin/plugins/template/rollback')).toBe(true)
		);
	});
});
