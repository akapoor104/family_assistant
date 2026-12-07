import { fireEvent, render, screen, within } from '@testing-library/svelte';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { mode } from '#lib/mode.svelte.ts';
import { ME, fakeFetch } from '#lib/test-fetch.ts';
import Sharing from './Sharing.svelte';

afterEach(() => {
	vi.unstubAllGlobals();
	mode.set('standard');
});

const entry = (id: string, name: string, kind: string, extra = {}) => ({
	id,
	name,
	family: 'f',
	kind,
	on: true,
	grants: [],
	people: [],
	...extra
});

const AUDIENCES = [
	{ audience: 'm_ana', name: 'Ana', kind: 'member' },
	{ audience: 'm_ben', name: 'Ben', kind: 'member' },
	{ audience: 'm_kit', name: 'Kit', kind: 'member' },
	{ audience: 'h_home', name: 'Home', kind: 'household' },
	{ audience: 'grandparents', name: 'Grandparents', kind: 'group' }
];

const SHARING = {
	audiences: AUDIENCES,
	subjects: [
		{
			id: 'm_ana',
			kind: 'member',
			name: 'Ana',
			relation: 'self',
			plugins: [
				entry('budget', 'Budget', 'money', {
					grants: [{ audience: 'm_ben', level: 'summary', set_at: '2026-12-01T10:00:00+00:00' }],
					people: [
						{ id: 'm_ben', name: 'Ben', level: 'summary', why: 'grant', status_words_only: false },
						{ id: 'm_kit', name: 'Kit', level: 'private', why: 'default', status_words_only: true }
					]
				}),
				entry('notes', 'Notes', 'general', { on: false })
			]
		},
		{
			id: 'm_kit',
			kind: 'member',
			name: 'Kit',
			relation: 'child',
			plugins: [
				entry('budget', 'Budget', 'money', {
					people: [
						{ id: 'm_ana', name: 'Ana', level: 'full', why: 'guardian', status_words_only: false },
						{ id: 'm_ben', name: 'Ben', level: 'private', why: 'default', status_words_only: false }
					]
				})
			]
		},
		{
			id: 'h_home',
			kind: 'household',
			name: 'Home',
			relation: 'household',
			plugins: [entry('home-care', 'Home care', 'general')]
		}
	]
};

const AUDIT = { subject: 'm_ana', next_before: null, entries: [] };

function routes(extra: Record<string, unknown> = {}) {
	return {
		'GET /api/me': ME,
		'GET /api/sharing': { body: SHARING },
		'GET /api/audit': { body: AUDIT },
		'GET /api/plugins': { body: { plugins: [] } },
		...extra
	} as Parameters<typeof fakeFetch>[0];
}

describe('Sharing', () => {
	it('lists subjects, plugins, kinds and what each level means', async () => {
		fakeFetch(routes());
		render(Sharing);
		expect(await screen.findByRole('heading', { name: /Ana/ })).toBeInTheDocument();
		expect(screen.getByRole('heading', { name: /Kit/ })).toBeInTheDocument();
		expect(screen.getByRole('heading', { name: /Home/ })).toBeInTheDocument();
		expect(screen.getAllByText(/Money · on/).length).toBeGreaterThan(0);
		expect(screen.getAllByText('Private').length).toBeGreaterThan(0);
		expect(screen.getByText(/They see a short status/)).toBeInTheDocument();
		// A plugin that is off has no controls.
		expect(screen.getByText(/Turned off for Ana/)).toBeInTheDocument();
		expect(screen.getByText(/other adults in this household are told/)).toBeInTheDocument();
		// Current explicit level shows in the control.
		const ben = screen.getAllByRole('combobox', { name: 'Ben' })[0] as HTMLSelectElement;
		expect(ben.value).toBe('summary');
	});

	it('sets a level and announces it', async () => {
		const updated = { ...SHARING.subjects[0].plugins[0], grants: [] };
		const calls = fakeFetch(routes({ 'PUT /api/sharing/budget': { body: updated } }));
		render(Sharing);
		const fieldsets = await screen.findAllByRole('group', { name: /Budget/ });
		const select = within(fieldsets[0]).getByRole('combobox', { name: 'Ben' });
		await fireEvent.change(select, { target: { value: 'full' } });
		await vi.waitFor(() => {
			const put = calls.find((c) => c.method === 'PUT');
			expect(put?.path).toBe('/api/sharing/budget');
			expect(put?.body).toEqual({ subject: 'm_ana', audience: 'm_ben', level: 'full' });
			expect(put?.headers['x-csrf-token']).toBe('tok');
		});
		await vi.waitFor(() =>
			expect(screen.getByRole('status')).toHaveTextContent('Ben: Budget for Ana is now Full.')
		);
	});

	it('can clear a level with Default', async () => {
		const calls = fakeFetch(routes({ 'PUT /api/sharing/budget': { body: SHARING.subjects[0].plugins[0] } }));
		render(Sharing);
		const fieldsets = await screen.findAllByRole('group', { name: /Budget/ });
		await fireEvent.change(within(fieldsets[0]).getByRole('combobox', { name: 'Ben' }), {
			target: { value: 'default' }
		});
		await vi.waitFor(() =>
			expect(calls.find((c) => c.method === 'PUT')?.body).toEqual({
				subject: 'm_ana',
				audience: 'm_ben',
				level: 'default'
			})
		);
	});

	it('shows fixed rules as locked rows and does not offer Full on money for a child', async () => {
		fakeFetch(routes());
		render(Sharing);
		const fieldsets = await screen.findAllByRole('group', { name: /Budget/ });
		// Kit's budget: Ana is a guardian, so no control for her.
		const kit = fieldsets[1];
		expect(within(kit).queryByRole('combobox', { name: 'Ana' })).toBeNull();
		expect(within(kit).getByText(/Full, always/)).toBeInTheDocument();
		// Ana's budget: Kit is a child; Full is not offered.
		const full = within(within(fieldsets[0]).getByRole('combobox', { name: 'Kit' })).getByRole(
			'option',
			{ name: 'Full' }
		);
		expect(full).toBeDisabled();
		expect(within(fieldsets[0]).getByText(/Status words only/)).toBeInTheDocument();
		// The owner is not an audience of their own data.
		expect(within(fieldsets[0]).queryByRole('combobox', { name: 'Ana' })).toBeNull();
	});

	it('asks for a fresh Google sign-in on recent_sign_in_required', async () => {
		fakeFetch(
			routes({ 'PUT /api/sharing/budget': { status: 403, body: { error: 'recent_sign_in_required' } } })
		);
		render(Sharing);
		const fieldsets = await screen.findAllByRole('group', { name: /Budget/ });
		const select = within(fieldsets[0]).getByRole('combobox', { name: 'Ben' }) as HTMLSelectElement;
		await fireEvent.change(select, { target: { value: 'full' } });
		expect(await screen.findByRole('alert')).toHaveTextContent(/sign in with Google again/);
		expect(screen.getByRole('link', { name: 'Sign in with Google again' })).toHaveAttribute(
			'href',
			'/auth/google/start'
		);
		// The control goes back to what is stored.
		expect(select.value).toBe('summary');
	});

	it('explains a fixed_rule refusal', async () => {
		fakeFetch(routes({ 'PUT /api/sharing/budget': { status: 409, body: { error: 'fixed_rule' } } }));
		render(Sharing);
		const fieldsets = await screen.findAllByRole('group', { name: /Budget/ });
		await fireEvent.change(within(fieldsets[0]).getByRole('combobox', { name: 'Ben' }), {
			target: { value: 'private' }
		});
		expect(await screen.findByRole('alert')).toHaveTextContent(/fixed rule/);
	});

	it('shows no controls on a hub', async () => {
		mode.set('hub');
		fakeFetch(routes());
		render(Sharing);
		await screen.findByRole('heading', { name: /Kit/ });
		expect(screen.queryAllByRole('combobox')).toHaveLength(0);
	});

	it('shows no controls in a PIN session and offers Google', async () => {
		fakeFetch(
			routes({
				'GET /api/me': {
					body: { ...ME.body, pin_session: true }
				}
			})
		);
		render(Sharing);
		await screen.findByRole('heading', { name: /Kit/ });
		expect(screen.queryAllByRole('combobox')).toHaveLength(0);
		expect(screen.getByText(/signed in with a PIN/)).toBeInTheDocument();
	});

	it('tells a child, in Kid mode, that parents look after sharing, and still shows their audit log', async () => {
		mode.set('kid');
		fakeFetch(
			routes({
				'GET /api/me': {
					body: { member: { id: 'm_kit', name: 'Kit', role: 'child', mode: 'kid' }, csrf_token: 'tok' }
				},
				'GET /api/sharing': { body: { subjects: [], audiences: [] } },
				'GET /api/audit': {
					body: {
						subject: 'm_kit',
						next_before: null,
						entries: [
							{
								id: 1,
								at: '2026-12-05T09:00:00+00:00',
								actor: { id: 'm_ana', name: 'Ana' },
								action: 'view',
								via: 'guardian',
								plugin: 'notes',
								detail: 'main'
							}
						]
					}
				}
			})
		);
		render(Sharing);
		expect(await screen.findByText(/Your parents look after who sees your things/)).toBeInTheDocument();
		expect(screen.queryAllByRole('combobox')).toHaveLength(0);
		expect(await screen.findByRole('heading', { name: 'Who looked at my things' })).toBeInTheDocument();
		expect(await screen.findByText('Ana')).toBeInTheDocument();
	});
});
