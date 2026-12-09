import { fireEvent, render, screen, within } from '@testing-library/svelte';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { mode } from '#lib/mode.svelte.ts';
import { ME, fakeFetch } from '#lib/test-fetch.ts';
import Reviews from './Reviews.svelte';

beforeEach(() => mode.set('standard'));
afterEach(() => vi.unstubAllGlobals());

const PERIODS = {
	periods: {
		month: [
			{ id: '2027-01', label: 'January 2027' },
			{ id: '2026-12', label: 'December 2026' }
		],
		quarter: [
			{ id: '2027-Q1', label: 'Q1 2027' },
			{ id: '2026-Q4', label: 'Q4 2026' }
		],
		year: [
			{ id: '2027', label: '2027' },
			{ id: '2026', label: '2026' }
		]
	},
	subjects: [
		{ id: 'm_ana', name: 'Ana', kind: 'self' },
		{ id: 'm_ben', name: 'Ben', kind: 'member' },
		{ id: 'family', name: 'Family', kind: 'family' }
	]
};

const section = {
	title: 'Workouts',
	highlights: ['Ran four times'],
	numbers: [{ label: 'Sessions', value: '4' }],
	next_steps: ['Book a long run']
};

const entry = (over: Record<string, unknown>) => ({
	subject: 'm_ana',
	subject_kind: 'member',
	subject_name: 'Ana',
	plugin: 'workouts',
	plugin_name: 'Workouts',
	family: 'growth',
	level: 'full',
	section,
	...over
});

function review(entries: unknown[], subject = 'm_ana', name = 'Ana', id = '2026-12') {
	return { body: { period: id, label: id, subject, subject_name: name, entries } };
}

describe('Reviews', () => {
	it('shows sections, and summary-only lines for Summary-level plugins', async () => {
		const calls = fakeFetch({
			'GET /api/me': ME,
			'GET /api/reviews/periods': { body: PERIODS },
			'GET /api/reviews': review([
				entry({}),
				entry({
					subject: 'm_ben',
					subject_name: 'Ben',
					plugin: 'home-care',
					plugin_name: 'Home care',
					level: 'summary',
					section: undefined,
					summary: { status: 'ok', headline: 'All tidy' }
				})
			])
		});
		render(Reviews);
		const article = await screen.findByRole('article', { name: 'Workouts, Ana' });
		expect(within(article).getByText('Ran four times')).toBeInTheDocument();
		expect(within(article).getByText('Sessions')).toBeInTheDocument();
		expect(within(article).getByText('Book a long run')).toBeInTheDocument();
		const summary = screen.getByRole('region', { name: 'Home care, Ben, summary only' });
		expect(summary).toHaveTextContent('All tidy');
		// It asked for the latest finished month, for me.
		expect(calls.some((c) => c.path === '/api/reviews?period=2026-12&subject=m_ana')).toBe(true);
	});

	it('asks again when the length, period or person changes', async () => {
		const calls = fakeFetch({
			'GET /api/me': ME,
			'GET /api/reviews/periods': { body: PERIODS },
			'GET /api/reviews': review([entry({})])
		});
		render(Reviews);
		await screen.findByRole('article');
		await fireEvent.click(screen.getByRole('radio', { name: 'Quarter' }));
		await vi.waitFor(() =>
			expect(calls.some((c) => c.path === '/api/reviews?period=2026-Q4&subject=m_ana')).toBe(true)
		);
		await fireEvent.change(screen.getByLabelText('Whose review'), { target: { value: 'family' } });
		await vi.waitFor(() =>
			expect(calls.some((c) => c.path === '/api/reviews?period=2026-Q4&subject=family')).toBe(true)
		);
		await fireEvent.click(screen.getByRole('radio', { name: 'Year' }));
		await vi.waitFor(() =>
			expect(calls.some((c) => c.path === '/api/reviews?period=2026&subject=family')).toBe(true)
		);
	});

	it('groups a family review by person', async () => {
		fakeFetch({
			'GET /api/me': ME,
			'GET /api/reviews/periods': { body: PERIODS },
			'GET /api/reviews': review(
				[entry({}), entry({ subject: 'm_ben', subject_name: 'Ben' })],
				'family',
				'Family'
			)
		});
		render(Reviews);
		await screen.findAllByRole('article');
		expect(screen.getByRole('heading', { name: 'Ana' })).toBeInTheDocument();
		expect(screen.getByRole('heading', { name: 'Ben' })).toBeInTheDocument();
	});

	it('says so when there is nothing to show', async () => {
		fakeFetch({
			'GET /api/me': ME,
			'GET /api/reviews/periods': { body: PERIODS },
			'GET /api/reviews': review([])
		});
		render(Reviews);
		expect(await screen.findByText(/Nothing to show for this period/)).toBeInTheDocument();
	});

	it('shows an error when the period is refused', async () => {
		fakeFetch({
			'GET /api/me': ME,
			'GET /api/reviews/periods': { body: PERIODS },
			'GET /api/reviews': { status: 400, body: { error: 'invalid' } }
		});
		render(Reviews);
		expect(await screen.findByRole('alert')).toBeInTheDocument();
	});

	it('uses plainer words in Kid mode and hides money sections', async () => {
		mode.set('kid');
		fakeFetch({
			'GET /api/me': ME,
			'GET /api/reviews/periods': { body: PERIODS },
			'GET /api/reviews': review([
				entry({ plugin: 'budget', plugin_name: 'Budget', family: 'money' }),
				entry({})
			])
		});
		render(Reviews);
		await screen.findByRole('article', { name: 'Workouts, Ana' });
		expect(screen.getByRole('heading', { level: 1 })).toHaveTextContent('My reviews');
		expect(screen.queryByRole('article', { name: 'Budget, Ana' })).toBeNull();
	});

	it('is readable in Senior mode', async () => {
		mode.set('senior');
		fakeFetch({
			'GET /api/me': ME,
			'GET /api/reviews/periods': { body: PERIODS },
			'GET /api/reviews': review([entry({})])
		});
		render(Reviews);
		expect(await screen.findByRole('article', { name: 'Workouts, Ana' })).toBeInTheDocument();
		expect(screen.getByLabelText('Period')).toBeInTheDocument();
	});
});
