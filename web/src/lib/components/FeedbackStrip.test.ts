import { fireEvent, render, screen } from '@testing-library/svelte';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { ME, fakeFetch } from '#lib/test-fetch.ts';
import { mode } from '#lib/mode.svelte.ts';
import FeedbackStrip from './FeedbackStrip.svelte';

afterEach(() => {
	vi.unstubAllGlobals();
	mode.set('standard');
});

const PATH = '/api/plugins/typing/view/plan/feedback';

const comment = {
	id: 'fb_1',
	plugin: 'typing',
	view: 'plan',
	subject: 'm_ben',
	from: 'm_cy',
	kind: 'comment',
	text: 'Great progress',
	at: '2027-01-04T05:00:00+00:00'
};
const cheer = { ...comment, id: 'fb_2', kind: 'cheer', text: undefined };

function list(over: object = {}) {
	return {
		body: {
			can_leave: true,
			owner: false,
			items: [cheer, comment],
			names: { m_cy: 'Cy' },
			...over
		}
	};
}

describe('FeedbackStrip', () => {
	it('lets a viewer comment and cheer, and lists what was left', async () => {
		const calls = fakeFetch({ 'GET /api/me': ME, [`GET ${PATH}`]: list(), [`POST ${PATH}`]: { status: 201, body: comment } });
		render(FeedbackStrip, { plugin: 'typing', view: 'plan', subject: 'm_ben' });
		expect(await screen.findByText('Great progress')).toBeInTheDocument();
		expect(calls[0].path).toBe(`${PATH}?subject=m_ben`);
		expect(screen.getAllByText('Cy')).toHaveLength(2);

		await fireEvent.click(screen.getByRole('button', { name: 'Cheer' }));
		await vi.waitFor(() =>
			expect(calls.find((c) => c.method === 'POST')?.body).toEqual({ kind: 'cheer' })
		);

		await fireEvent.input(screen.getByLabelText('Comment'), { target: { value: ' Well done ' } });
		await fireEvent.click(screen.getByRole('button', { name: 'Send comment' }));
		await vi.waitFor(() => {
			const posts = calls.filter((c) => c.method === 'POST');
			expect(posts[1]?.body).toEqual({ kind: 'comment', text: 'Well done' });
		});
	});

	it('shows the owner only what was left', async () => {
		fakeFetch({ [`GET ${PATH}`]: list({ can_leave: false, owner: true }) });
		render(FeedbackStrip, { plugin: 'typing', view: 'plan' });
		expect(await screen.findByText('Great progress')).toBeInTheDocument();
		expect(screen.queryByRole('button', { name: 'Cheer' })).toBeNull();
		expect(screen.queryByLabelText('Comment')).toBeNull();
	});

	it('shows nothing when the server refuses or there is nothing to show', async () => {
		fakeFetch({});
		const { container } = render(FeedbackStrip, { plugin: 'typing', view: 'plan' });
		await vi.waitFor(() => expect(fetch).toHaveBeenCalled());
		expect(container.querySelector('section')).toBeNull();
	});

	it('says so when the server refuses a post', async () => {
		fakeFetch({
			'GET /api/me': ME,
			[`GET ${PATH}`]: list(),
			[`POST ${PATH}`]: { status: 404, body: { error: 'not_found' } }
		});
		render(FeedbackStrip, { plugin: 'typing', view: 'plan' });
		await fireEvent.click(await screen.findByRole('button', { name: 'Cheer' }));
		expect(await screen.findByRole('alert')).toBeInTheDocument();
	});

	it('reads in Kid mode with simple words and touch-size buttons', async () => {
		mode.set('kid');
		fakeFetch({ [`GET ${PATH}`]: list({ items: [] }) });
		render(FeedbackStrip, { plugin: 'typing', view: 'plan' });
		expect(await screen.findByRole('heading', { name: 'Say something nice' })).toBeInTheDocument();
		expect(screen.getByText('Nothing yet.')).toBeInTheDocument();
		expect(screen.getByRole('button', { name: 'Cheer' })).toBeInTheDocument();
	});
});
