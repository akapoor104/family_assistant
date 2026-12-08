import { fireEvent, render, screen } from '@testing-library/svelte';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { ME, fakeFetch } from '#lib/test-fetch.ts';
import { bytes } from '#lib/format.ts';
import System from './System.svelte';
import SystemLink from './SystemLink.svelte';

afterEach(() => vi.unstubAllGlobals());

function summary(suspended: boolean) {
	return {
		now: '2027-01-04T09:00:00Z',
		suspension_rule: { failures: 5, window_minutes: 10 },
		plugins: [
			{
				id: 'notes',
				name: 'Notes',
				state: suspended ? 'suspended' : 'active',
				live_version: '0.1.0',
				failures_recent: suspended ? 5 : 0,
				can_roll_back: true,
				...(suspended
					? { suspended_at: '2027-01-04T08:50:00Z', last_error: 'plugin call timed out' }
					: {})
			},
			{
				id: 'trips',
				name: 'Trips',
				state: 'pending_approval',
				live_version: null,
				failures_recent: 0,
				can_roll_back: false
			}
		],
		bus: { queued: 2, dead_letters: 1 },
		backup: { state: 'ok', last_at: '2027-01-03T02:00:00Z', size_bytes: 12_400_000 },
		drive_backup: { state: 'not_connected', last_ok_at: null, last_failure_at: null, failure: null },
		disk: { free_bytes: 52_000_000_000, total_bytes: 500_000_000_000 },
		database: { size_bytes: 3_400_000 },
		ai_spend: { state: 'not_configured' },
		local_model: { state: 'not_configured' },
		speech: { state: 'not_configured' }
	};
}

const deadLetter = {
	event: 'evt_1',
	topic: 'note.added',
	plugin: 'notes',
	owner_kind: 'member',
	died_at: '2027-01-04T08:00:00Z',
	attempts: 5,
	error: 'plugin call timed out'
};

describe('System', () => {
	it('shows plugin states, events, backup, storage and what arrives later', async () => {
		fakeFetch({
			'GET /api/admin/system': { body: summary(false) },
			'GET /api/admin/dead-letters': { body: { dead_letters: [] } }
		});
		render(System);
		expect(await screen.findByText(/Running/)).toBeInTheDocument();
		expect(screen.getByText(/Waiting for approval/)).toBeInTheDocument();
		expect(screen.getByText(/2 waiting to be delivered/)).toBeInTheDocument();
		expect(screen.getByText(/12 MB/)).toBeInTheDocument();
		expect(screen.getByText(/Disk space free: 52 GB/)).toBeInTheDocument();
		expect(screen.getByText(/Database size: 3.4 MB/)).toBeInTheDocument();
		expect(screen.getAllByText('Not set up yet')).toHaveLength(3);
		expect(screen.queryByRole('button', { name: /Resume/ })).toBeNull();
	});

	it('says what online AI spending is, or why it is off', async () => {
		const on = {
			...summary(false),
			ai_spend: { state: 'ok', summary: '$6.00 of $20.00', pricing: 'reviewed', reason: null }
		};
		fakeFetch({
			'GET /api/admin/system': { body: on },
			'GET /api/admin/dead-letters': { body: { dead_letters: [] } }
		});
		const { unmount } = render(System);
		expect(await screen.findByText(/\$6.00 of \$20.00 this month/)).toBeInTheDocument();
		unmount();
		const off = {
			...summary(false),
			ai_spend: { state: 'unavailable', reason: 'pricing_unreviewed', pricing: 'unreviewed' }
		};
		fakeFetch({
			'GET /api/admin/system': { body: off },
			'GET /api/admin/dead-letters': { body: { dead_letters: [] } }
		});
		render(System);
		expect(await screen.findByText(/price list has not been reviewed/)).toBeInTheDocument();
		expect(screen.getByRole('link', { name: 'AI budget' })).toHaveAttribute(
			'href',
			'/settings/budget'
		);
	});

	it('says the backup is unknown when the server does not know the folder', async () => {
		const s = { ...summary(false), backup: { state: 'unknown' } };
		fakeFetch({
			'GET /api/admin/system': { body: s },
			'GET /api/admin/dead-letters': { body: { dead_letters: [] } }
		});
		render(System);
		expect(await screen.findByText(/Unknown: the server does not know/)).toBeInTheDocument();
	});

	it('resumes a paused plugin', async () => {
		let paused = true;
		const calls = fakeFetch({
			'GET /api/me': ME,
			'GET /api/admin/system': () => ({ body: summary(paused) }),
			'GET /api/admin/dead-letters': { body: { dead_letters: [] } },
			'POST /api/admin/plugins/notes/resume': () => {
				paused = false;
				return { body: { plugin: 'notes', state: 'active' } };
			}
		});
		render(System);
		expect(await screen.findByText(/Paused by the system/)).toBeInTheDocument();
		expect(screen.getByText(/Last error: plugin call timed out/)).toBeInTheDocument();
		await fireEvent.click(screen.getByRole('button', { name: 'Resume Notes' }));
		expect(await screen.findByText(/Running/)).toBeInTheDocument();
		expect(calls.some((c) => c.method === 'POST' && c.headers['x-csrf-token'] === 'tok')).toBe(true);
	});

	it('lists dead letters and retries or discards them', async () => {
		let listed = [deadLetter];
		const calls = fakeFetch({
			'GET /api/me': ME,
			'GET /api/admin/system': { body: summary(false) },
			'GET /api/admin/dead-letters': () => ({ body: { dead_letters: listed } }),
			'POST /api/admin/dead-letters/evt_1/notes/retry': () => {
				listed = [];
				return { body: { ok: true } };
			}
		});
		render(System);
		expect(await screen.findByText('note.added')).toBeInTheDocument();
		expect(screen.getByText(/member, 5 attempts/)).toBeInTheDocument();
		await fireEvent.click(screen.getByRole('button', { name: 'Retry note.added' }));
		await vi.waitFor(() => expect(screen.queryByText('note.added')).toBeNull());
		expect(calls.some((c) => c.path === '/api/admin/dead-letters/evt_1/notes/retry')).toBe(true);
	});

	it('discards a dead letter', async () => {
		let listed = [deadLetter];
		const calls = fakeFetch({
			'GET /api/me': ME,
			'GET /api/admin/system': { body: summary(false) },
			'GET /api/admin/dead-letters': () => ({ body: { dead_letters: listed } }),
			'POST /api/admin/dead-letters/evt_1/notes/discard': () => {
				listed = [];
				return { body: { ok: true } };
			}
		});
		render(System);
		await fireEvent.click(await screen.findByRole('button', { name: 'Discard note.added' }));
		await vi.waitFor(() => expect(screen.queryByText('note.added')).toBeNull());
		expect(calls.some((c) => c.path.endsWith('/discard'))).toBe(true);
	});

	it('shows nothing but "not available" to members who are not admins', async () => {
		fakeFetch({ 'GET /api/admin/system': { status: 404, body: { error: 'not_found' } } });
		render(System);
		expect(await screen.findByText('This is not available.')).toBeInTheDocument();
		expect(screen.queryByRole('heading', { name: 'Plugins' })).toBeNull();
	});

	it('formats sizes', () => {
		expect(bytes(null)).toBe('Unknown');
		expect(bytes(999)).toBe('999 bytes');
		expect(bytes(1_500)).toBe('1.5 KB');
		expect(bytes(52_000_000_000)).toBe('52 GB');
	});
});

describe('SystemLink', () => {
	it('leads admins to the System screen', async () => {
		fakeFetch({ 'GET /api/me': ME });
		render(SystemLink);
		expect(await screen.findByRole('link', { name: 'Open the System screen' })).toHaveAttribute(
			'href',
			'/settings/system'
		);
	});

	it('is hidden from other members', async () => {
		const calls = fakeFetch({
			'GET /api/me': {
				body: { member: { id: 'm_kid', name: 'Kai', role: 'child', mode: 'kid' }, csrf_token: 'tok' }
			}
		});
		render(SystemLink);
		await vi.waitFor(() => expect(calls.length).toBe(1));
		expect(screen.queryByRole('link', { name: /System/ })).toBeNull();
	});
});
