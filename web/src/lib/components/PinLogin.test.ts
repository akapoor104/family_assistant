import { fireEvent, render, screen } from '@testing-library/svelte';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { mode } from '#lib/mode.svelte.ts';
import { fakeFetch } from '#lib/test-fetch.ts';
import PinLogin from './PinLogin.svelte';
import PinPad from './PinPad.svelte';

afterEach(() => {
	mode.set('standard');
	localStorage.clear();
	vi.unstubAllGlobals();
});

const profiles = {
	device: { name: 'Kitchen', kind: 'shared' },
	profiles: [
		{ id: 'm_kit', name: 'Kit', locked: false },
		{ id: 'm_lou', name: 'Lou', locked: true }
	]
};

async function type(digits: string) {
	for (const d of digits) await fireEvent.click(screen.getByRole('button', { name: d }));
}

describe('PinPad', () => {
	it('collects 4 to 8 digits and hands them over once', async () => {
		const onsubmit = vi.fn();
		render(PinPad, { onsubmit });
		const go = screen.getByRole('button', { name: 'Sign in' });
		expect(go).toBeDisabled();
		await type('123');
		expect(go).toBeDisabled();
		await type('4');
		expect(go).toBeEnabled();
		await fireEvent.click(screen.getByRole('button', { name: 'Delete last digit' }));
		expect(go).toBeDisabled();
		await type('45678999');
		expect(screen.getByRole('img', { name: '8 digits entered' })).toBeInTheDocument();
		await fireEvent.click(go);
		expect(onsubmit).toHaveBeenCalledExactlyOnceWith('12345678');
		expect(screen.getByRole('img', { name: '0 digits entered' })).toBeInTheDocument();
	});
});

describe('PinLogin', () => {
	it('picks a profile, takes the PIN and signs in without a session token', async () => {
		const calls = fakeFetch({
			'GET /api/pin/profiles': { body: profiles },
			'POST /api/pin/login': { body: {} }
		});
		const onsignedin = vi.fn();
		render(PinLogin, { onsignedin });
		await fireEvent.click(await screen.findByRole('button', { name: 'Kit' }));
		expect(screen.getByText('PIN for Kit')).toBeInTheDocument();
		await type('4821');
		await fireEvent.click(screen.getByRole('button', { name: 'Sign in' }));
		await vi.waitFor(() => expect(onsignedin).toHaveBeenCalled());
		const login = calls.find((c) => c.path === '/api/pin/login')!;
		expect(login.body).toEqual({ member_id: 'm_kit', pin: '4821' });
		// There is no session yet, so no /api/me round trip and no token.
		expect(login.headers['x-csrf-token']).toBeUndefined();
		expect(calls.some((c) => c.path === '/api/me')).toBe(false);
	});

	it('says when the PIN is wrong and lets the person try again', async () => {
		fakeFetch({
			'GET /api/pin/profiles': { body: profiles },
			'POST /api/pin/login': { status: 401, body: { error: 'invalid_pin' } }
		});
		const onsignedin = vi.fn();
		render(PinLogin, { onsignedin });
		await fireEvent.click(await screen.findByRole('button', { name: 'Kit' }));
		await type('0000');
		await fireEvent.click(screen.getByRole('button', { name: 'Sign in' }));
		expect(await screen.findByRole('alert')).toHaveTextContent('That PIN is not right');
		expect(onsignedin).not.toHaveBeenCalled();
		expect(screen.getByRole('button', { name: '1' })).toBeEnabled();
	});

	it('goes back to the picker when the profile locks', async () => {
		let locked = false;
		fakeFetch({
			'GET /api/pin/profiles': () => ({
				body: {
					...profiles,
					profiles: [{ id: 'm_kit', name: 'Kit', locked }]
				}
			}),
			'POST /api/pin/login': () => {
				locked = true;
				return { status: 423, body: { error: 'locked' } };
			}
		});
		render(PinLogin, { onsignedin: vi.fn() });
		await fireEvent.click(await screen.findByRole('button', { name: 'Kit' }));
		await type('0000');
		await fireEvent.click(screen.getByRole('button', { name: 'Sign in' }));
		expect(await screen.findByRole('alert')).toHaveTextContent('locked');
		expect(await screen.findByRole('button', { name: /Kit/ })).toBeDisabled();
	});

	it('does not let a locked profile be chosen', async () => {
		fakeFetch({ 'GET /api/pin/profiles': { body: profiles } });
		render(PinLogin, { onsignedin: vi.fn() });
		expect(await screen.findByRole('button', { name: /Lou/ })).toBeDisabled();
	});

	it('explains an unenrolled device and offers Google', async () => {
		fakeFetch({ 'GET /api/pin/profiles': { status: 404, body: { error: 'not_found' } } });
		render(PinLogin, { onsignedin: vi.fn() });
		expect(await screen.findByText(/not set up for PIN sign-in/)).toBeInTheDocument();
		expect(screen.getByRole('link', { name: /Google/ })).toHaveAttribute('href', '/auth/google/start');
	});

	it('uses simple wording in Kid and Senior modes, through the wording token only', async () => {
		fakeFetch({ 'GET /api/pin/profiles': { body: profiles } });
		for (const m of ['kid', 'senior'] as const) {
			mode.set(m);
			const { unmount } = render(PinLogin, { onsignedin: vi.fn() });
			expect(await screen.findByRole('heading', { name: 'Who are you?' })).toBeInTheDocument();
			await fireEvent.click(await screen.findByRole('button', { name: 'Kit' }));
			expect(screen.getByText('Hi Kit! Type your number.')).toBeInTheDocument();
			expect(screen.getByRole('button', { name: 'Go' })).toBeInTheDocument();
			unmount();
		}
		mode.set('standard');
		render(PinLogin, { onsignedin: vi.fn() });
		expect(await screen.findByRole('heading', { name: 'Sign in with your PIN' })).toBeInTheDocument();
	});
});
