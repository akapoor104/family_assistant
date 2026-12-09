import { fireEvent, render, screen, within } from '@testing-library/svelte';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { ME, fakeFetch } from '#lib/test-fetch.ts';
import Feed from './Feed.svelte';

afterEach(() => vi.unstubAllGlobals());

const milestone = {
	item: {
		id: 'fd_1',
		kind: 'milestone',
		from: 'm_ben',
		to: 'family',
		plugin: 'typing',
		text: 'Typing milestone',
		reactions: [],
		at: '2027-01-04T05:00:00+00:00'
	},
	from_name: 'Ben',
	to_name: 'The family',
	plugin_name: 'Typing',
	cheered_by_me: false,
	can_decide: false
};

const ask = {
	item: {
		id: 'fd_2',
		kind: 'ask_to_see',
		from: 'm_cy',
		to: 'm_ana',
		plugin: 'typing',
		text: 'Asked to see Typing at the full level.',
		level: 'full',
		state: 'pending',
		reactions: [],
		at: '2027-01-04T06:00:00+00:00'
	},
	from_name: 'Cy',
	to_name: 'Ana',
	plugin_name: 'Typing',
	cheered_by_me: false,
	can_decide: true
};

const note = {
	item: {
		id: 'fd_3',
		kind: 'note',
		from: 'm_cy',
		to: 'm_ana',
		text: 'Well done',
		reactions: [{ by: 'm_ben', kind: 'cheer' }],
		at: '2027-01-04T07:00:00+00:00'
	},
	from_name: 'Cy',
	to_name: 'Ana',
	plugin_name: null,
	cheered_by_me: false,
	can_decide: false
};

const PEOPLE = {
	members: [
		{ id: 'm_ben', name: 'Ben' },
		{ id: 'm_cy', name: 'Cy' }
	],
	households: [{ id: 'h_home', name: 'Home' }]
};

const DISCOVERY = {
	plugins: [
		{
			id: 'typing',
			name: 'Typing',
			family: 'growth',
			description: 'Practice typing',
			on: true,
			discoverable: false,
			users: [{ id: 'm_ben', name: 'Ben' }]
		}
	]
};

function routes(extra: Record<string, never | object> = {}) {
	return {
		'GET /api/me': ME,
		'GET /api/feed': { body: { entries: [note, ask, milestone], next_before: null } },
		'GET /api/feed/people': { body: PEOPLE },
		'GET /api/feed/discovery': { body: DISCOVERY },
		...extra
	};
}

describe('Feed', () => {
	it('shows items, requests waiting for me, and who uses what', async () => {
		fakeFetch(routes());
		render(Feed);
		expect(await screen.findByText('Ben: Typing milestone')).toBeInTheDocument();
		expect(screen.getByText('Well done')).toBeInTheDocument();
		const waiting = screen.getByRole('region', { name: /Waiting for your answer/ });
		expect(waiting).toHaveTextContent('Cy asked Ana to see everything of Typing');
		expect(within(waiting).getByRole('button', { name: 'Approve' })).toBeInTheDocument();
		expect(screen.getByText('Ben uses Typing')).toBeInTheDocument();
		// The note's cheer count.
		expect(screen.getByRole('button', { name: /Cheer · 1/ })).toBeInTheDocument();
	});

	it('cheers and takes the cheer back', async () => {
		const calls = fakeFetch(
			routes({
				'POST /api/feed/fd_1/cheer': {
					body: {
						...milestone,
						cheered_by_me: true,
						item: { ...milestone.item, reactions: [{ by: 'm_ana', kind: 'cheer' }] }
					}
				},
				'DELETE /api/feed/fd_1/cheer': { body: milestone }
			})
		);
		render(Feed);
		const card = (await screen.findByText('Ben: Typing milestone')).closest('li')!;
		await fireEvent.click(within(card).getByRole('button', { name: 'Cheer' }));
		const cheered = await within(card).findByRole('button', { name: /Cheered · 1/ });
		expect(calls.some((c) => c.method === 'POST' && c.path === '/api/feed/fd_1/cheer')).toBe(true);
		await fireEvent.click(cheered);
		expect(await within(card).findByRole('button', { name: 'Cheer' })).toBeInTheDocument();
	});

	it('sends a note to a chosen member, household or the family', async () => {
		const calls = fakeFetch(routes({ 'POST /api/feed/notes': { status: 201, body: note } }));
		render(Feed);
		await screen.findByText('Ben: Typing milestone');
		const send = screen.getByRole('button', { name: 'Send' });
		expect(send).toBeDisabled();
		await fireEvent.change(screen.getByLabelText('To'), { target: { value: 'm_cy' } });
		await fireEvent.input(screen.getByLabelText('Note'), { target: { value: 'Hello Cy' } });
		await fireEvent.click(send);
		const post = calls.find((c) => c.method === 'POST' && c.path === '/api/feed/notes');
		expect(post?.body).toEqual({ to: 'm_cy', text: 'Hello Cy' });
		expect(await screen.findByText('Note sent.')).toBeInTheDocument();
		const options = within(screen.getByLabelText('To')).getAllByRole('option');
		expect(options.map((o) => o.textContent)).toEqual([
			'The whole family',
			'Home (household)',
			'Ben',
			'Cy'
		]);
	});

	it('approves and declines requests addressed to me', async () => {
		const calls = fakeFetch(
			routes({
				'POST /api/feed/asks/fd_2/approve': { body: { ...ask, can_decide: false } },
				'POST /api/feed/asks/fd_2/decline': { body: { ...ask, can_decide: false } }
			})
		);
		render(Feed);
		await fireEvent.click(await screen.findByRole('button', { name: 'Approve' }));
		await fireEvent.click(await screen.findByRole('button', { name: 'Decline' }));
		const paths = calls.filter((c) => c.method === 'POST').map((c) => c.path);
		expect(paths).toContain('/api/feed/asks/fd_2/approve');
		expect(paths).toContain('/api/feed/asks/fd_2/decline');
	});

	it('marks that I use a plugin, and asks to see what someone uses', async () => {
		const calls = fakeFetch(
			routes({
				'PUT /api/feed/discovery/typing': { body: { plugin: 'typing', discoverable: true } },
				'POST /api/feed/asks': { status: 201, body: ask }
			})
		);
		render(Feed);
		await fireEvent.click(
			await screen.findByRole('checkbox', { name: /Let the family see that I use Typing/ })
		);
		const put = calls.find((c) => c.method === 'PUT');
		expect(put?.body).toEqual({ discoverable: true });
		await fireEvent.click(await screen.findByRole('button', { name: 'Ask to see' }));
		const post = calls.find((c) => c.method === 'POST' && c.path === '/api/feed/asks');
		expect(post?.body).toEqual({ to: 'm_ben', plugin: 'typing', level: 'summary' });
	});

	it('says why a change failed', async () => {
		fakeFetch(routes({ 'POST /api/feed/notes': { status: 400, body: { error: 'invalid' } } }));
		render(Feed);
		await screen.findByText('Ben: Typing milestone');
		await fireEvent.input(screen.getByLabelText('Note'), { target: { value: 'x' } });
		await fireEvent.click(screen.getByRole('button', { name: 'Send' }));
		expect(await screen.findByRole('alert')).toBeInTheDocument();
	});
});
