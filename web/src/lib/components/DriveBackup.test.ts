import { fireEvent, render, screen } from '@testing-library/svelte';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { ME, fakeFetch } from '#lib/test-fetch.ts';
import DriveBackup from './DriveBackup.svelte';

afterEach(() => {
	vi.unstubAllGlobals();
});

const drive = {
	connected: false,
	mine: false,
	broken: false,
	last_ok_at: null,
	last_failure_at: null,
	failure: null
};
const base = { available: true, can_connect: true, features: [], drive };

describe('DriveBackup', () => {
	it('shows nothing to someone who is not an admin, or without Google', async () => {
		fakeFetch({
			'GET /api/me': ME,
			'GET /api/google': { body: { available: true, can_connect: true, features: [] } }
		});
		const { unmount } = render(DriveBackup);
		await new Promise((r) => setTimeout(r, 20));
		expect(screen.queryByText(/Backup to Google Drive/)).toBeNull();
		unmount();
		fakeFetch({ 'GET /api/me': ME, 'GET /api/google': { body: { ...base, available: false } } });
		render(DriveBackup);
		await new Promise((r) => setTimeout(r, 20));
		expect(screen.queryByText(/Backup to Google Drive/)).toBeNull();
	});

	it('asks Google for Drive only when the button is pressed', async () => {
		const calls = fakeFetch({
			'GET /api/me': ME,
			'GET /api/google': { body: base },
			'POST /api/google/connect': { body: { url: 'https://accounts.example/consent?state=x' } }
		});
		const go = vi.fn();
		render(DriveBackup, { go });
		const button = await screen.findByRole('button', { name: 'Connect Google Drive' });
		expect(calls.some((c) => c.method === 'POST')).toBe(false);
		await fireEvent.click(button);
		await vi.waitFor(() => expect(go).toHaveBeenCalledWith('https://accounts.example/consent?state=x'));
		expect(calls.find((c) => c.method === 'POST')?.body).toEqual({ features: ['drive'] });
	});

	it('says when the last copy worked or failed, and turns it off', async () => {
		let state: unknown = {
			...base,
			drive: {
				...drive,
				connected: true,
				mine: true,
				last_ok_at: '2026-12-06T02:00:00Z',
				last_failure_at: '2026-12-07T02:00:00Z',
				failure: 'unreachable'
			}
		};
		const calls = fakeFetch({
			'GET /api/me': ME,
			'GET /api/google': () => ({ body: state }),
			'DELETE /api/google/drive': () => {
				state = base;
				return { body: { cleaned: true } };
			}
		});
		render(DriveBackup);
		await screen.findByText(/Google could not be reached/);
		expect(screen.getByText(/Last copy to Google Drive:/)).toBeTruthy();
		await fireEvent.click(screen.getByRole('button', { name: 'Turn off Google Drive backup' }));
		await screen.findByRole('button', { name: 'Connect Google Drive' });
		expect(calls.some((c) => c.method === 'DELETE' && c.path === '/api/google/drive')).toBe(true);
	});

	it('offers to connect again when Google dropped the connection, and shows what came back', async () => {
		fakeFetch({
			'GET /api/me': ME,
			'GET /api/google': {
				body: {
					...base,
					drive: { ...drive, connected: true, mine: true, broken: true, failure: 'grant_broken' }
				}
			}
		});
		render(DriveBackup, { search: '?drive_error=cancelled' });
		await screen.findByRole('button', { name: 'Connect Google Drive again' });
		expect(screen.getByText('Nothing was connected.')).toBeTruthy();
		expect(screen.getByText(/no longer accepts the connection. Connect it again/)).toBeTruthy();
	});

	it('does not offer to turn off another admin’s connection', async () => {
		fakeFetch({
			'GET /api/me': ME,
			'GET /api/google': { body: { ...base, drive: { ...drive, connected: true } } }
		});
		render(DriveBackup);
		await screen.findByText('Connected by another admin.');
		expect(screen.queryByRole('button')).toBeNull();
	});
});
