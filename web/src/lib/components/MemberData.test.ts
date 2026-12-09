import { fireEvent, render, screen, within } from '@testing-library/svelte';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { fakeFetch } from '#lib/test-fetch.ts';
import type { Member } from '#lib/people.ts';
import Members from './Members.svelte';

afterEach(() => {
	vi.unstubAllGlobals();
	vi.restoreAllMocks();
});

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

const meOf = (m: Member) => ({
	body: { member: { id: m.id, name: m.name, role: m.role, mode: m.mode }, csrf_token: 'tok', children: [] }
});

describe('Members: export and delete', () => {
	it('asks the admin to type the name, mentions backups, then deletes', async () => {
		const calls = fakeFetch({
			'GET /api/me': meOf(ana),
			'GET /api/members': { body: { members: [ana, nan] } },
			'POST /api/members/m_nan/delete': { body: { deleted: 'm_nan', rows: 3 } }
		});
		render(Members);
		const card = within(await screen.findByRole('article', { name: 'Nan' }));
		await fireEvent.click(card.getByRole('button', { name: 'Delete Nan' }));
		const dialog = within(screen.getByRole('alertdialog', { name: 'Delete Nan?' }));
		expect(dialog.getByText(/Backups still hold this data/)).toBeInTheDocument();
		const go = dialog.getByRole('button', { name: /Delete Nan for good/ });
		expect(go).toBeDisabled();
		await fireEvent.input(dialog.getByLabelText(/Type Nan to confirm/), { target: { value: 'Nana' } });
		expect(go).toBeDisabled();
		await fireEvent.input(dialog.getByLabelText(/Type Nan to confirm/), { target: { value: 'Nan' } });
		expect(go).toBeEnabled();
		await fireEvent.click(go);
		await vi.waitFor(() => expect(calls.some((c) => c.method === 'POST')).toBe(true));
		const post = calls.find((c) => c.method === 'POST')!;
		expect(post.path).toBe('/api/members/m_nan/delete');
		expect(post.body).toEqual({ name: 'Nan' });
		expect(post.headers['x-csrf-token']).toBe('tok');
		// The list reloads afterwards.
		await vi.waitFor(() => expect(calls[calls.length - 1].method).toBe('GET'));
	});

	it('sends nothing when cancelled and offers nothing to non-admins', async () => {
		const calls = fakeFetch({
			'GET /api/me': meOf(ana),
			'GET /api/members': { body: { members: [ana, nan] } }
		});
		const { unmount } = render(Members);
		const card = within(await screen.findByRole('article', { name: 'Nan' }));
		await fireEvent.click(card.getByRole('button', { name: 'Delete Nan' }));
		await fireEvent.click(screen.getByRole('button', { name: 'Cancel' }));
		expect(screen.queryByRole('alertdialog')).toBeNull();
		expect(calls.filter((c) => c.method !== 'GET')).toEqual([]);
		unmount();

		fakeFetch({
			'GET /api/me': meOf(nan),
			'GET /api/members': { body: { members: [nan] } }
		});
		render(Members);
		await screen.findByRole('article', { name: 'Nan' });
		expect(screen.queryByRole('button', { name: /Export data/ })).toBeNull();
		expect(screen.queryByRole('button', { name: /Delete/ })).toBeNull();
	});

	it('asks for a fresh Google sign-in when the server says the sign-in is stale', async () => {
		fakeFetch({
			'GET /api/me': meOf(ana),
			'GET /api/members': { body: { members: [ana, nan] } },
			'POST /api/members/m_nan/delete': { status: 403, body: { error: 'recent_sign_in_required' } }
		});
		render(Members);
		const card = within(await screen.findByRole('article', { name: 'Nan' }));
		await fireEvent.click(card.getByRole('button', { name: 'Delete Nan' }));
		await fireEvent.input(screen.getByLabelText(/Type Nan to confirm/), { target: { value: 'Nan' } });
		await fireEvent.click(screen.getByRole('button', { name: /Delete Nan for good/ }));
		expect(await screen.findByRole('alert')).toHaveTextContent('sign in with Google again');
		expect(screen.getByRole('link', { name: 'Sign in with Google again' })).toHaveAttribute(
			'href',
			'/auth/google/start'
		);
	});

	it('explains the last admin refusal and exports with a warning', async () => {
		const calls = fakeFetch({
			'GET /api/me': meOf(ana),
			'GET /api/members': { body: { members: [ana] } },
			'POST /api/members/m_ana/delete': { status: 409, body: { error: 'last_admin' } },
			'POST /api/members/m_ana/export': { body: {} }
		});
		URL.createObjectURL = vi.fn(() => 'blob:x');
		URL.revokeObjectURL = vi.fn();
		const click = vi.spyOn(HTMLAnchorElement.prototype, 'click').mockImplementation(() => {});
		render(Members);
		const card = within(await screen.findByRole('article', { name: 'Ana' }));
		await fireEvent.click(card.getByRole('button', { name: 'Export data of Ana' }));
		expect(await screen.findByRole('status')).toHaveTextContent('not encrypted');
		expect(click).toHaveBeenCalled();
		expect(calls.some((c) => c.path === '/api/members/m_ana/export')).toBe(true);

		await fireEvent.click(card.getByRole('button', { name: 'Delete Ana' }));
		await fireEvent.input(screen.getByLabelText(/Type Ana to confirm/), { target: { value: 'Ana' } });
		await fireEvent.click(screen.getByRole('button', { name: /Delete Ana for good/ }));
		expect(await screen.findByRole('alert')).toHaveTextContent('at least one admin');
	});
});
