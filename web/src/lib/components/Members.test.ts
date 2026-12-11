import { fireEvent, render, screen, within } from '@testing-library/svelte';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { mode } from '#lib/mode.svelte.ts';
import { fakeFetch, type Call } from '#lib/test-fetch.ts';
import type { Member } from '#lib/people.ts';
import Members from './Members.svelte';

afterEach(() => {
	mode.set('standard');
	localStorage.clear();
	vi.unstubAllGlobals();
});

/** Waits until `n` changes were sent and the screen reloaded after the last. */
async function settled(calls: Call[], n: number) {
	await vi.waitFor(() => {
		expect(calls.filter((c) => c.method !== 'GET').length).toBe(n);
		expect(calls[calls.length - 1].method).toBe('GET');
	});
	await new Promise((r) => setTimeout(r, 30));
}

const member = (over: Partial<Member> & Pick<Member, 'id' | 'name' | 'role'>): Member => ({
	mode: 'standard',
	birth_year: null,
	email: null,
	guardians: [],
	households: [],
	pin: { allowed: false, set: false, locked: false },
	...over
});

const ana = member({ id: 'm_ana', name: 'Ana', role: 'admin', email: 'ana@example.org' });
const nan = member({ id: 'm_nan', name: 'Nan', role: 'adult', email: 'nan@example.org' });
const kit = member({
	id: 'm_kit',
	name: 'Kit',
	role: 'child',
	mode: 'kid',
	guardians: ['m_ana'],
	pin: { allowed: false, set: true, locked: true }
});

const meOf = (m: Member, children: { id: string; name: string }[] = []) => ({
	body: {
		member: { id: m.id, name: m.name, role: m.role, mode: m.mode },
		csrf_token: 'tok',
		children
	}
});

describe('Members', () => {
	it('lets an admin set and clear a generation, offering only what fits the role', async () => {
		const calls = fakeFetch({
			'GET /api/me': meOf(ana),
			'GET /api/members': { body: { members: [ana, nan, kit] } },
			'POST /api/members/m_nan/generation': { body: { ...nan, generation: 'grandparent' } },
			'POST /api/members/m_kit/generation': { body: { ...kit, generation: null } }
		});
		render(Members);
		const nanCard = await screen.findByRole('article', { name: 'Nan' });
		const nanSelect = within(nanCard).getByLabelText('Generation') as HTMLSelectElement;
		expect([...nanSelect.options].map((o) => o.value)).toEqual(['', 'parent', 'grandparent', 'other']);
		const kitSelect = within(screen.getByRole('article', { name: 'Kit' })).getByLabelText(
			'Generation'
		) as HTMLSelectElement;
		expect([...kitSelect.options].map((o) => o.value)).toEqual(['', 'child']);

		await fireEvent.change(nanSelect, { target: { value: 'grandparent' } });
		await settled(calls, 1);
		await fireEvent.change(
			within(screen.getByRole('article', { name: 'Kit' })).getByLabelText('Generation'),
			{ target: { value: '' } }
		);
		await settled(calls, 2);
		const posts = calls.filter((c) => c.method === 'POST');
		expect(posts.map((c) => [c.path, c.body])).toEqual([
			['/api/members/m_nan/generation', { generation: 'grandparent' }],
			['/api/members/m_kit/generation', { generation: null }]
		]);
	});

	it('shows no generation control to someone who is not an admin', async () => {
		fakeFetch({
			'GET /api/me': meOf(nan),
			'GET /api/members': { body: { members: [ana, nan] } }
		});
		render(Members);
		const card = await screen.findByRole('article', { name: 'Nan' });
		expect(within(card).queryByLabelText('Generation')).toBeNull();
	});

	it('lets an admin invite an adult with an email', async () => {
		const calls = fakeFetch({
			'GET /api/me': meOf(ana),
			'GET /api/members': { body: { members: [ana, nan] } },
			'POST /api/members': { status: 201, body: nan }
		});
		render(Members);
		await screen.findByRole('article', { name: 'Nan' });
		await fireEvent.input(screen.getByLabelText('Name'), { target: { value: 'Zed' } });
		await fireEvent.input(screen.getByLabelText('Google email'), { target: { value: 'zed@example.org' } });
		await fireEvent.click(screen.getByRole('button', { name: 'Invite' }));
		await vi.waitFor(() => expect(calls.some((c) => c.method === 'POST')).toBe(true));
		const post = calls.find((c) => c.method === 'POST')!;
		expect(post.body).toEqual({ name: 'Zed', role: 'adult', email: 'zed@example.org' });
		expect(post.headers['x-csrf-token']).toBe('tok');
	});

	it('adds a child with parents and no email', async () => {
		const calls = fakeFetch({
			'GET /api/me': meOf(ana),
			'GET /api/members': { body: { members: [ana, nan] } },
			'POST /api/members': { status: 201, body: kit }
		});
		render(Members);
		await screen.findByRole('article', { name: 'Nan' });
		await fireEvent.change(within(screen.getByRole('heading', { name: 'Invite someone' }).closest('form')!).getByLabelText('Role'), {
			target: { value: 'child' }
		});
		expect(screen.queryByLabelText('Google email')).toBeNull();
		await fireEvent.input(screen.getByLabelText('Name'), { target: { value: 'Pip' } });
		await fireEvent.click(screen.getByRole('checkbox', { name: 'Ana' }));
		await fireEvent.click(screen.getByRole('button', { name: 'Add child' }));
		await vi.waitFor(() => expect(calls.some((c) => c.method === 'POST')).toBe(true));
		expect(calls.find((c) => c.method === 'POST')!.body).toEqual({
			name: 'Pip',
			role: 'child',
			guardians: ['m_ana']
		});
	});

	it('changes a role and allows a PIN for an adult', async () => {
		const calls = fakeFetch({
			'GET /api/me': meOf(ana),
			'GET /api/members': { body: { members: [ana, nan] } },
			'POST /api/members/m_nan/role': { body: nan },
			'POST /api/members/m_nan/pin-allowed': { body: nan }
		});
		render(Members);
		const card = within(await screen.findByRole('article', { name: 'Nan' }));
		await fireEvent.change(card.getByLabelText('Role'), { target: { value: 'admin' } });
		await settled(calls, 1);
		await fireEvent.click(card.getByRole('checkbox', { name: /Allow PIN sign-in/ }));
		await settled(calls, 2);
		expect(calls.filter((c) => c.method === 'POST').map((c) => c.body)).toEqual([
			{ role: 'admin' },
			{ allowed: true }
		]);
	});

	it("offers a guardian their child's mode, PIN and unlock, and sends each", async () => {
		const calls = fakeFetch({
			'GET /api/me': meOf(ana, [{ id: 'm_kit', name: 'Kit' }]),
			'GET /api/members': { body: { members: [ana, kit] } },
			'POST /api/members/m_kit/mode': { body: kit },
			'POST /api/members/m_kit/pin': { body: kit },
			'POST /api/members/m_kit/unlock': { body: kit }
		});
		render(Members);
		const card = within(await screen.findByRole('article', { name: 'Kit' }));
		await fireEvent.change(card.getByLabelText('Display mode'), { target: { value: 'standard' } });
		await settled(calls, 1);
		await fireEvent.input(card.getByLabelText(/New PIN/), { target: { value: '4821' } });
		await fireEvent.click(card.getByRole('button', { name: 'Change PIN' }));
		await settled(calls, 2);
		await fireEvent.click(card.getByRole('button', { name: 'Unlock Kit' }));
		await settled(calls, 3);
		expect(calls.filter((c) => c.method === 'POST').map((c) => [c.path, c.body])).toEqual([
			['/api/members/m_kit/mode', { mode: 'standard' }],
			['/api/members/m_kit/pin', { pin: '4821' }],
			['/api/members/m_kit/unlock', {}]
		]);
	});

	it('shows an admin who is not a guardian no controls for the child', async () => {
		fakeFetch({
			'GET /api/me': meOf(ana),
			'GET /api/members': { body: { members: [ana, kit] } }
		});
		render(Members);
		const card = within(await screen.findByRole('article', { name: 'Kit' }));
		expect(card.queryByLabelText('Display mode')).toBeNull();
		expect(card.queryByLabelText(/PIN/)).toBeNull();
		expect(card.queryByRole('button', { name: /Unlock/ })).toBeNull();
		// Admins still manage who the parents are.
		expect(card.getByLabelText('Add a parent to Kit')).toBeInTheDocument();
	});

	it('keeps a child with at least one parent', async () => {
		fakeFetch({
			'GET /api/me': meOf(ana),
			'GET /api/members': { body: { members: [ana, kit] } }
		});
		render(Members);
		const card = within(await screen.findByRole('article', { name: 'Kit' }));
		expect(card.getByRole('button', { name: 'Remove Ana as parent of Kit' })).toBeDisabled();
	});

	it('shows a member who is not an admin only what is theirs', async () => {
		fakeFetch({
			'GET /api/me': meOf(nan),
			'GET /api/members': { body: { members: [nan] } }
		});
		render(Members);
		const card = within(await screen.findByRole('article', { name: 'Nan' }));
		expect(card.getByLabelText('Display mode')).toBeInTheDocument();
		expect(card.queryByLabelText('Role')).toBeNull();
		expect(screen.queryByRole('heading', { name: 'Invite someone' })).toBeNull();
	});

	it('explains refusals in plain words', async () => {
		fakeFetch({
			'GET /api/me': meOf(ana),
			'GET /api/members': { body: { members: [ana, nan] } },
			'POST /api/members/m_nan/role': { status: 409, body: { error: 'last_admin' } }
		});
		render(Members);
		const card = within(await screen.findByRole('article', { name: 'Nan' }));
		await fireEvent.change(card.getByLabelText('Role'), { target: { value: 'admin' } });
		expect(await screen.findByRole('alert')).toHaveTextContent('at least one admin');
	});

	it('uses simple words in Kid and Senior modes', async () => {
		fakeFetch({
			'GET /api/me': meOf(ana),
			'GET /api/members': { body: { members: [ana] } }
		});
		for (const m of ['kid', 'senior'] as const) {
			mode.set(m);
			const { unmount } = render(Members);
			expect(await screen.findByRole('heading', { name: 'Family' })).toBeInTheDocument();
			unmount();
		}
	});
});
