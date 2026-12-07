// Households, Devices and Delegates screens, and the rule that none of the
// people screens look at the mode's name.
import { fireEvent, render, screen, within } from '@testing-library/svelte';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { mode } from '#lib/mode.svelte.ts';
import { ME, fakeFetch, type Call } from '#lib/test-fetch.ts';
import Delegates from './Delegates.svelte';
import Devices from './Devices.svelte';
import Households from './Households.svelte';

afterEach(() => {
	mode.set('standard');
	localStorage.clear();
	vi.unstubAllGlobals();
});

/**
 * Waits until `n` changes have been sent and the screen has reloaded after the
 * last one, so the next action finds its controls enabled again.
 */
async function settled(calls: Call[], n: number) {
	await vi.waitFor(() => {
		const changes = calls.filter((c) => c.method !== 'GET').length;
		expect(changes).toBe(n);
		expect(calls[calls.length - 1].method).toBe('GET');
	});
	await new Promise((r) => setTimeout(r, 30));
}

const person = (id: string, name: string, role = 'adult') => ({
	id,
	name,
	role,
	mode: 'standard',
	birth_year: null,
	guardians: [],
	households: [],
	pin: { allowed: false, set: false, locked: false }
});
const people = [person('m_ana', 'Ana', 'admin'), person('m_ben', 'Ben'), person('m_kit', 'Kit', 'child')];

describe('Households', () => {
	const home = {
		id: 'h_home',
		name: 'Home',
		members: [{ id: 'm_ana', name: 'Ana', role: 'admin' }]
	};

	it('lets an admin create, rename and change membership', async () => {
		const calls = fakeFetch({
			'GET /api/me': ME,
			'GET /api/households': { body: { households: [home] } },
			'GET /api/members': { body: { members: people } },
			'POST /api/households': { status: 201, body: home },
			'POST /api/households/h_home/rename': { body: home },
			'POST /api/households/h_home/members': { body: home },
			'DELETE /api/households/h_home/members/m_ana': { body: home }
		});
		render(Households);
		const card = within(await screen.findByRole('article', { name: 'Home' }));
		await screen.findByRole('option', { name: 'Ben' });
		await fireEvent.change(card.getByLabelText('Add a member to Home'), { target: { value: 'm_ben' } });
		await settled(calls, 1);
		await fireEvent.click(card.getByRole('button', { name: 'Remove Ana from Home' }));
		await settled(calls, 2);
		await fireEvent.input(card.getByLabelText('Rename'), { target: { value: 'Our home' } });
		await fireEvent.click(card.getByRole('button', { name: 'Rename Home' }));
		await settled(calls, 3);
		await fireEvent.input(screen.getByLabelText('New household name'), { target: { value: 'Grandparents' } });
		await fireEvent.click(screen.getByRole('button', { name: 'Create household' }));
		await settled(calls, 4);
		expect(calls.filter((c) => c.method !== 'GET').map((c) => [c.method, c.path, c.body])).toEqual([
			['POST', '/api/households/h_home/members', { member_id: 'm_ben' }],
			['DELETE', '/api/households/h_home/members/m_ana', undefined],
			['POST', '/api/households/h_home/rename', { name: 'Our home' }],
			['POST', '/api/households', { name: 'Grandparents' }]
		]);
		expect(calls.filter((c) => c.method !== 'GET').every((c) => c.headers['x-csrf-token'] === 'tok')).toBe(true);
	});

	it('shows a member their own household without controls', async () => {
		fakeFetch({
			'GET /api/me': { body: { ...ME.body, member: { ...ME.body.member, role: 'adult' } } },
			'GET /api/households': { body: { households: [home] } }
		});
		render(Households);
		const card = within(await screen.findByRole('article', { name: 'Home' }));
		expect(card.queryByRole('button')).toBeNull();
		expect(screen.queryByLabelText('New household name')).toBeNull();
	});
});

describe('Devices', () => {
	const device = (over = {}) => ({
		id: 'dev_1',
		name: 'Kitchen tablet',
		kind: 'shared',
		member_id: null,
		created_at: '2026-12-07T10:00:00Z',
		last_seen_at: '2026-12-07T10:00:00Z',
		revoked_at: null,
		current: true,
		...over
	});

	it('is hidden from members who are not admins', async () => {
		const calls = fakeFetch({ 'GET /api/devices': { status: 403, body: { error: 'not_admin' } } });
		render(Devices);
		await vi.waitFor(() => expect(calls.length).toBe(1));
		await vi.waitFor(() => expect(screen.queryByRole('heading', { name: 'Devices' })).toBeNull());
	});

	it('enrols this device and revokes another', async () => {
		const calls = fakeFetch({
			'GET /api/me': ME,
			'GET /api/devices': {
				body: { devices: [device(), device({ id: 'dev_2', name: 'Old phone', kind: 'personal', member_id: 'm_ben', current: false })] }
			},
			'GET /api/members': { body: { members: people } },
			'POST /api/devices': { status: 201, body: device() },
			'POST /api/devices/dev_2/revoke': { body: device({ id: 'dev_2' }) }
		});
		render(Devices);
		expect(await screen.findByText(/This device/)).toBeInTheDocument();
		expect(await screen.findByText(/Personal \(Ben\)/)).toBeInTheDocument();
		await fireEvent.click(screen.getByRole('button', { name: 'Revoke Old phone' }));
		await settled(calls, 1);

		await fireEvent.input(screen.getByLabelText('Name'), { target: { value: 'Hall' } });
		await fireEvent.click(screen.getByRole('radio', { name: /Personal/ }));
		const enrol = screen.getByRole('button', { name: 'Enrol this device' });
		expect(enrol).toBeDisabled();
		await fireEvent.change(screen.getByLabelText('Owner'), { target: { value: 'm_kit' } });
		await fireEvent.click(enrol);
		await settled(calls, 2);
		expect(calls.filter((c) => c.method === 'POST').map((c) => [c.path, c.body])).toEqual([
			['/api/devices/dev_2/revoke', {}],
			['/api/devices', { name: 'Hall', kind: 'personal', member_id: 'm_kit' }]
		]);
	});

	it('enrols a shared device without an owner', async () => {
		const calls = fakeFetch({
			'GET /api/me': ME,
			'GET /api/devices': { body: { devices: [] } },
			'GET /api/members': { body: { members: people } },
			'POST /api/devices': { status: 201, body: device() }
		});
		render(Devices);
		expect(await screen.findByText('No devices are enrolled.')).toBeInTheDocument();
		await fireEvent.input(screen.getByLabelText('Name'), { target: { value: 'Kitchen' } });
		await fireEvent.click(screen.getByRole('button', { name: 'Enrol this device' }));
		await vi.waitFor(() => expect(calls.some((c) => c.method === 'POST')).toBe(true));
		expect(calls.find((c) => c.method === 'POST')!.body).toEqual({ name: 'Kitchen', kind: 'shared' });
	});
});

describe('Delegates', () => {
	const given = { id: 'dlg_1', plugin: 'health', delegate: { id: 'm_ben', name: 'Ben' }, created_at: '2026-12-07T10:00:00Z' };
	const plugins = {
		plugins: [
			{ id: 'health', name: 'Health', version: '0.1.0', family: 'x', scope: 'member', description: '', views: [] }
		]
	};

	it('is hidden from children', async () => {
		const calls = fakeFetch({ 'GET /api/delegates': { status: 403, body: { error: 'adults_only' } } });
		render(Delegates);
		await vi.waitFor(() => expect(calls.length).toBe(1));
		await vi.waitFor(() => expect(screen.queryByRole('heading', { name: 'Delegates' })).toBeNull());
	});

	it('lists grants given and received, grants one and withdraws one', async () => {
		const calls = fakeFetch({
			'GET /api/me': ME,
			'GET /api/plugins': { body: plugins },
			'GET /api/delegates': {
				body: {
					given: [given],
					received: [{ id: 'dlg_9', plugin: 'health', owner: { id: 'm_nan', name: 'Nan' }, created_at: '2026-12-07T10:00:00Z' }],
					adults: [{ id: 'm_ben', name: 'Ben' }]
				}
			},
			'POST /api/delegates': { status: 201, body: given },
			'DELETE /api/delegates/dlg_1': { body: {} }
		});
		render(Delegates);
		expect(await screen.findByText(/Ben: Health/)).toBeInTheDocument();
		expect(screen.getByText(/Nan: Health/)).toBeInTheDocument();
		await fireEvent.click(screen.getByRole('button', { name: 'Withdraw Health from Ben' }));
		await settled(calls, 1);
		await fireEvent.change(screen.getByLabelText('Who'), { target: { value: 'm_ben' } });
		await fireEvent.change(screen.getByLabelText('Plugin'), { target: { value: 'health' } });
		await fireEvent.click(screen.getByRole('button', { name: 'Give permission' }));
		await settled(calls, 2);
		expect(calls.filter((c) => c.method !== 'GET').map((c) => [c.method, c.path, c.body])).toEqual([
			['DELETE', '/api/delegates/dlg_1', undefined],
			['POST', '/api/delegates', { delegate_id: 'm_ben', plugin: 'health' }]
		]);
	});

	it('asks for a fresh Google sign-in when the server does', async () => {
		fakeFetch({
			'GET /api/me': ME,
			'GET /api/plugins': { body: plugins },
			'GET /api/delegates': { body: { given: [], received: [], adults: [{ id: 'm_ben', name: 'Ben' }] } },
			'POST /api/delegates': { status: 403, body: { error: 'recent_sign_in_required' } }
		});
		render(Delegates);
		await screen.findByLabelText('Who');
		await fireEvent.change(screen.getByLabelText('Who'), { target: { value: 'm_ben' } });
		await fireEvent.change(screen.getByLabelText('Plugin'), { target: { value: 'health' } });
		await fireEvent.click(screen.getByRole('button', { name: 'Give permission' }));
		expect(await screen.findByRole('alert')).toHaveTextContent('sign in with Google again');
	});

	it('uses simple words in Kid and Senior modes', async () => {
		fakeFetch({
			'GET /api/plugins': { body: plugins },
			'GET /api/delegates': { body: { given: [], received: [], adults: [] } }
		});
		for (const m of ['kid', 'senior'] as const) {
			mode.set(m);
			const { unmount } = render(Delegates);
			expect(await screen.findByRole('heading', { name: 'Helpers' })).toBeInTheDocument();
			unmount();
		}
	});
});

const sources = import.meta.glob('./*.svelte', {
	query: '?raw',
	import: 'default',
	eager: true
}) as Record<string, string>;

describe('the people screens', () => {
	it('never look at the mode by name (differences come from design tokens)', () => {
		const files = ['Members', 'Households', 'Devices', 'Delegates', 'PinLogin', 'PinPad'];
		for (const f of files) {
			const source = sources[`./${f}.svelte`];
			expect(source, `${f} source`).toBeTruthy();
			expect(source, f).not.toMatch(/mode\.current|['"](kid|senior|hub|standard)['"]/);
		}
	});
});
