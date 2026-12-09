import { fireEvent, render, screen } from '@testing-library/svelte';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { fakeFetch, ME } from '#lib/test-fetch.ts';
import Hub from './Hub.svelte';
import HubDisplays from './HubDisplays.svelte';
import HubEnrol from './HubEnrol.svelte';

afterEach(() => {
	vi.unstubAllGlobals();
	vi.useRealTimers();
	localStorage.clear();
});

const page = {
	display: { id: 'hub_1', name: 'Kitchen' },
	household: { id: 'h_home', name: 'Home' },
	now: '2027-01-04T09:00:00-08:00',
	timezone: 'America/Los_Angeles',
	tasks: [
		{ title: 'Buy milk', due: '2027-01-04', severity: 'info', assignee: 'Mom' },
		{ title: 'Private reminder', due: null, severity: 'info', assignee: 'Dad' }
	],
	cards: [
		{
			plugin: 'home',
			name: 'Home upkeep',
			subject: 'h_home',
			subject_name: 'Home',
			card: { status: 'attention', headline: '2 open jobs' }
		}
	]
};

describe('Hub', () => {
	it('shows the clock, today and the cards, with nothing to press', async () => {
		fakeFetch({ 'GET /api/hub': { body: page } });
		render(Hub);
		expect(await screen.findByText('Buy milk')).toBeInTheDocument();
		expect(screen.getByText('Private reminder')).toBeInTheDocument();
		expect(screen.getByText('2 open jobs')).toBeInTheDocument();
		expect(screen.getByLabelText('Time')).toHaveTextContent(/9:00/);
		expect(screen.queryByRole('button')).toBeNull();
		expect(screen.queryByRole('textbox')).toBeNull();
		expect(screen.queryByRole('link')).toBeNull();
	});

	it('asks again by itself and keeps nothing in the browser', async () => {
		let n = 0;
		const calls = fakeFetch({
			'GET /api/hub': () => ({
				body: { ...page, tasks: [{ ...page.tasks[0], title: `Task ${++n}` }] }
			})
		});
		render(Hub, { refreshMs: 20 });
		await screen.findByText('Task 1');
		await vi.waitFor(() => expect(screen.getByText(/Task [2-9]/)).toBeInTheDocument());
		expect(calls.every((c) => c.method === 'GET' && c.path === '/api/hub')).toBe(true);
		expect(localStorage.length).toBe(0);
	});

	it('says so when the display is not set up or was revoked, and stops asking', async () => {
		const calls = fakeFetch({ 'GET /api/hub': { status: 401, body: { error: 'unauthorized' } } });
		render(Hub, { refreshMs: 20 });
		expect(await screen.findByText('This display is not set up')).toBeInTheDocument();
		const seen = calls.length;
		await new Promise((r) => setTimeout(r, 80));
		expect(calls.length).toBe(seen);
	});
});

describe('HubEnrol', () => {
	it('trades the code in the link for the display cookie, without a session token', async () => {
		const calls = fakeFetch({ 'POST /api/hub/enrol': { body: {} } });
		history.replaceState(null, '', '/hub/enrol#abc123');
		const onenrolled = vi.fn();
		render(HubEnrol, { onenrolled });
		await vi.waitFor(() => expect(onenrolled).toHaveBeenCalled());
		expect(calls[0].body).toEqual({ code: 'abc123' });
		expect(calls[0].headers['x-csrf-token']).toBeUndefined();
		expect(location.hash).toBe('');
	});

	it('explains a link that did not work', async () => {
		fakeFetch({ 'POST /api/hub/enrol': { status: 404, body: { error: 'not_found' } } });
		history.replaceState(null, '', '/hub/enrol#old');
		render(HubEnrol, { onenrolled: vi.fn() });
		expect(await screen.findByText('This link did not work')).toBeInTheDocument();
	});
});

describe('HubDisplays', () => {
	const displays = [
		{
			id: 'hub_1',
			name: 'Kitchen',
			household: { id: 'h_home', name: 'Home' },
			state: 'enrolled',
			created_at: '2027-01-04T00:00:00Z',
			last_seen_at: null,
			revoked_at: null
		}
	];

	it('makes a set-up link once and revokes a display', async () => {
		const calls = fakeFetch({
			'GET /api/me': ME,
			'GET /api/hub/displays': { body: { displays } },
			'GET /api/households': { body: { households: [{ id: 'h_home', name: 'Home' }] } },
			'POST /api/hub/displays': {
				status: 201,
				body: { enrol_path: '/hub/enrol#secretcode', enrol_code: 'secretcode' }
			},
			'POST /api/hub/displays/hub_1/revoke': { body: {} }
		});
		render(HubDisplays);
		expect(await screen.findByText('Kitchen')).toBeInTheDocument();
		await fireEvent.input(screen.getByLabelText('Name'), { target: { value: 'Hall' } });
		await fireEvent.change(screen.getByLabelText('Household'), { target: { value: 'h_home' } });
		await fireEvent.click(screen.getByRole('button', { name: 'Make set-up link' }));
		const field = (await screen.findByLabelText('Set-up link')) as HTMLInputElement;
		expect(field.value).toContain('/hub/enrol#secretcode');
		const made = calls.find((c) => c.path === '/api/hub/displays' && c.method === 'POST')!;
		expect(made.body).toEqual({ name: 'Hall', household_id: 'h_home' });
		await fireEvent.click(screen.getByRole('button', { name: 'Revoke Kitchen' }));
		await vi.waitFor(() =>
			expect(calls.some((c) => c.path === '/api/hub/displays/hub_1/revoke')).toBe(true)
		);
	});

	it('shows nothing to a member who is not an admin', async () => {
		fakeFetch({ 'GET /api/hub/displays': { status: 403, body: { error: 'not_admin' } } });
		render(HubDisplays);
		await vi.waitFor(() => expect(screen.queryByText('Hub displays')).toBeNull());
	});
});
