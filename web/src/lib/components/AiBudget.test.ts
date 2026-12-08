import { fireEvent, render, screen } from '@testing-library/svelte';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { ME, fakeFetch } from '#lib/test-fetch.ts';
import AiBudget from './AiBudget.svelte';
import BudgetLink from './BudgetLink.svelte';

afterEach(() => vi.unstubAllGlobals());

const NOT_ADMIN = {
	status: 200,
	body: { member: { id: 'm_bo', name: 'Bo', role: 'adult', mode: 'standard' }, csrf_token: 'tok' }
};

function budget(extra: Record<string, unknown> = {}) {
	return {
		month: '2027-01',
		state: 'ok',
		percent: 30,
		caps: { family_usd: 20, research_usd: 8, research_daily_limit: 10, plugins: { gifts: 5 } },
		defaults: { family_usd: 20, research_usd: 8, research_daily_limit: 10 },
		spent: {
			total_usd: 6,
			research_usd: 1.5,
			by_plugin: [
				{ plugin: 'gifts', calls: 3, usd: 4.5, research_usd: 1.5 },
				{ plugin: 'trips', calls: 1, usd: 1.5, research_usd: 0 }
			]
		},
		pricing: {
			state: 'reviewed',
			reviewer: 'Pat',
			reviewed_on: '2027-01-02',
			checked_on: '2026-12-08',
			sources: ['https://platform.claude.com/docs/en/about-claude/pricing'],
			models: ['anthropic/claude-haiku-5-5']
		},
		steps: [{ step: 'cloud', model: 'claude-haiku-5-5', priced: true }],
		hosted: { available: true, reason: null },
		cache_entries: 2,
		...extra
	};
}

describe('AiBudget', () => {
	it('shows nothing to someone who is not an admin, and asks the server for nothing', async () => {
		const calls = fakeFetch({ 'GET /api/me': NOT_ADMIN });
		render(AiBudget);
		await new Promise((r) => setTimeout(r, 20));
		expect(screen.queryByText('AI budget')).toBeNull();
		expect(calls.some((c) => c.path.includes('/api/admin/ai/budget'))).toBe(false);
	});

	it('shows the month, the plugins and the reviewed price list', async () => {
		fakeFetch({ 'GET /api/me': ME, 'GET /api/admin/ai/budget': { body: budget() } });
		render(AiBudget);
		await screen.findByText('$6.00');
		expect(screen.getByText(/of \$20\.00/)).toBeTruthy();
		expect(screen.getByText(/gifts: \$4\.50/)).toBeTruthy();
		expect(screen.getByText(/Reviewed by Pat on 2027-01-02/)).toBeTruthy();
		expect(screen.queryByTestId('ai-reason')).toBeNull();
		expect((screen.getByLabelText(/Monthly budget/) as HTMLInputElement).value).toBe('20');
		expect((screen.getByLabelText('Limit 1') as HTMLInputElement).value).toBe('5');
	});

	it('says why online AI is off when the price list is not reviewed', async () => {
		fakeFetch({
			'GET /api/me': ME,
			'GET /api/admin/ai/budget': {
				body: budget({
					pricing: { ...budget().pricing, state: 'unreviewed', reviewer: null, reviewed_on: null },
					hosted: { available: false, reason: 'pricing_unreviewed' },
					steps: [{ step: 'cloud', model: 'claude-haiku-5-5', priced: true }]
				})
			}
		});
		render(AiBudget);
		const reason = await screen.findByTestId('ai-reason');
		expect(reason.textContent).toMatch(/checked the price list/);
		expect(screen.getByText(/Not reviewed yet/)).toBeTruthy();
		expect(screen.getByText(/nobody has checked them/)).toBeTruthy();
	});

	it('says so when a model has no price, and when the month is used up', async () => {
		fakeFetch({
			'GET /api/me': ME,
			'GET /api/admin/ai/budget': {
				body: budget({
					hosted: { available: false, reason: 'no_price' },
					steps: [{ step: 'cloud', model: 'new-model', priced: false }]
				})
			}
		});
		const { unmount } = render(AiBudget);
		expect((await screen.findByTestId('ai-reason')).textContent).toMatch(/has no price/);
		expect(screen.getByText(/has no price$/)).toBeTruthy();
		unmount();
		fakeFetch({
			'GET /api/me': ME,
			'GET /api/admin/ai/budget': {
				body: budget({
					state: 'stopped',
					percent: 100,
					hosted: { available: false, reason: 'monthly_cap' }
				})
			}
		});
		render(AiBudget);
		expect((await screen.findByTestId('ai-reason')).textContent).toMatch(/used up/);
		expect(screen.getByRole('alert').textContent).toMatch(/used up/);
	});

	it('saves the limits, including a plugin limit, and shows what the server kept', async () => {
		const calls = fakeFetch({
			'GET /api/me': ME,
			'GET /api/admin/ai/budget': { body: budget() },
			'PUT /api/admin/ai/budget': (call) => {
				const b = call.body as { family_usd: number };
				return {
					body: budget({
						caps: {
							family_usd: b.family_usd,
							research_usd: 8,
							research_daily_limit: 3,
							plugins: { trips: 2.5 }
						}
					})
				};
			}
		});
		render(AiBudget);
		const family = (await screen.findByLabelText(/Monthly budget/)) as HTMLInputElement;
		await fireEvent.input(family, { target: { value: '25' } });
		await fireEvent.input(screen.getByLabelText(/Research requests/), { target: { value: '3' } });
		await fireEvent.input(screen.getByLabelText('Plugin 1'), { target: { value: 'trips' } });
		await fireEvent.input(screen.getByLabelText('Limit 1'), { target: { value: '2.5' } });
		await fireEvent.click(screen.getByRole('button', { name: 'Save limits' }));
		await screen.findByText('Saved.');
		expect(calls.find((c) => c.method === 'PUT')?.body).toEqual({
			family_usd: 25,
			research_usd: 8,
			research_daily_limit: 3,
			plugins: { trips: 2.5 }
		});
		expect((screen.getByLabelText('Plugin 1') as HTMLInputElement).value).toBe('trips');
	});

	it('refuses nonsense before asking the server, and shows the server’s refusal', async () => {
		const calls = fakeFetch({
			'GET /api/me': ME,
			'GET /api/admin/ai/budget': { body: budget() },
			'PUT /api/admin/ai/budget': { status: 400, body: { error: 'invalid' } }
		});
		render(AiBudget);
		const family = (await screen.findByLabelText(/Monthly budget/)) as HTMLInputElement;
		await fireEvent.input(family, { target: { value: 'lots' } });
		await fireEvent.click(screen.getByRole('button', { name: 'Save limits' }));
		expect((await screen.findByRole('alert')).textContent).toMatch(/as numbers/);
		await fireEvent.input(family, { target: { value: '5' } });
		await fireEvent.click(screen.getByRole('button', { name: 'Save limits' }));
		expect((await screen.findByRole('alert')).textContent).toMatch(/research share/);
		expect(calls.some((c) => c.method === 'PUT')).toBe(false);
		await fireEvent.input(family, { target: { value: '25' } });
		await fireEvent.click(screen.getByRole('button', { name: 'Save limits' }));
		await vi.waitFor(() => expect(calls.some((c) => c.method === 'PUT')).toBe(true));
		await screen.findByRole('alert');
	});
});

describe('BudgetLink', () => {
	it('leads admins to the screen and shows nobody else anything', async () => {
		fakeFetch({ 'GET /api/me': ME });
		const { unmount } = render(BudgetLink);
		const link = await screen.findByRole('link', { name: 'Open the AI budget' });
		expect(link.getAttribute('href')).toBe('/settings/budget');
		unmount();
		fakeFetch({ 'GET /api/me': NOT_ADMIN });
		render(BudgetLink);
		await new Promise((r) => setTimeout(r, 20));
		expect(screen.queryByRole('link', { name: 'Open the AI budget' })).toBeNull();
	});
});
