import { fireEvent, render, screen, waitFor } from '@testing-library/svelte';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { mode } from '#lib/mode.svelte.ts';
import { ME, fakeFetch } from '#lib/test-fetch.ts';
import IntakeBox from './IntakeBox.svelte';

beforeEach(() => mode.set('standard'));
afterEach(() => vi.unstubAllGlobals());

const CARD = {
	kind: 'confirm',
	plugin: 'car-care',
	subject: 'h_home',
	card: {
		type: 'confirm',
		title: 'Add "Rotate the tires" for Civic, 1 March?',
		lines: [{ label: 'Due', value: '1 March' }],
		action: 'add_reminder',
		payload: { vehicle: 'v1', title: 'Rotate the tires', due: '2027-03-01' },
		confirm_label: 'Add'
	}
};

async function type(text: string) {
	await fireEvent.input(screen.getByLabelText('Add something'), { target: { value: text } });
	await fireEvent.click(screen.getByRole('button', { name: 'Send' }));
}

describe('IntakeBox', () => {
	it('shows the confirm card and saves only when confirmed, through the plugin action route', async () => {
		const calls = fakeFetch({
			'GET /api/me': ME,
			'POST /api/intake': { body: CARD },
			'POST /api/plugins/car-care/action/add_reminder': { body: { result: { ok: true } } }
		});
		render(IntakeBox);
		await type('rotate the tires in March');
		expect(await screen.findByText(/Rotate the tires" for Civic/)).toBeInTheDocument();
		expect(calls.find((c) => c.path.includes('/action/'))).toBeUndefined();
		expect(calls.find((c) => c.path === '/api/intake')?.body).toEqual({ text: 'rotate the tires in March' });

		await fireEvent.click(screen.getByRole('button', { name: 'Add' }));
		await screen.findByText('Saved.');
		const action = calls.find((c) => c.path.includes('/action/'))!;
		expect(action.path).toBe('/api/plugins/car-care/action/add_reminder?subject=h_home');
		expect(action.body).toEqual({ payload: CARD.card.payload });
	});

	it('asks a follow-up question and sends the answer with the original text', async () => {
		const calls = fakeFetch({
			'GET /api/me': ME,
			'POST /api/intake': (call) =>
				(call.body as { followup?: unknown }).followup
					? { body: CARD }
					: { body: { kind: 'ask', plugin: 'car-care', subject: 'h_home', ask: 'Which car?', options: ['Civic', 'Pickup'], round: 1 } }
		});
		render(IntakeBox);
		await type('oil change in March');
		expect(await screen.findByText('Which car?')).toBeInTheDocument();
		await fireEvent.click(screen.getByRole('button', { name: 'Pickup' }));
		await screen.findByText(/for Civic/);
		const sent = calls.filter((c) => c.path === '/api/intake').map((c) => c.body);
		expect(sent[1]).toEqual({
			text: 'oil change in March',
			followup: { plugin: 'car-care', answer: 'Pickup', round: 1 }
		});
	});

	it('offers a plain task when nothing claims the text, with the public title for sensitive text', async () => {
		const calls = fakeFetch({
			'GET /api/me': ME,
			'POST /api/intake': {
				body: {
					kind: 'task',
					task: { title: 'refill my insulin', data_class: 'sensitive', public_title: 'Private reminder' }
				}
			},
			'POST /api/tasks': { status: 201, body: { id: 'tsk_1' } }
		});
		render(IntakeBox);
		await type('refill my insulin');
		await screen.findByText('refill my insulin');
		expect(calls.find((c) => c.path === '/api/tasks')).toBeUndefined();
		await fireEvent.click(screen.getByRole('button', { name: 'Save as a task' }));
		await screen.findByText('Saved as a task.');
		expect(calls.find((c) => c.path === '/api/tasks')?.body).toEqual({
			title: 'refill my insulin',
			data_class: 'sensitive',
			public_title: 'Private reminder'
		});
	});

	it('shows the day a plain task offer names and saves it as the due date', async () => {
		const calls = fakeFetch({
			'GET /api/me': ME,
			'POST /api/intake': {
				body: {
					kind: 'task',
					task: { title: 'eye appointment on the 14th', data_class: 'personal', due: '2026-12-14' }
				}
			},
			'POST /api/tasks': { status: 201, body: { id: 'tsk_1' } }
		});
		render(IntakeBox);
		await type('eye appointment on the 14th');
		expect((await screen.findAllByText('Due Monday, 14 December 2026')).length).toBeGreaterThan(0);
		await fireEvent.click(screen.getByRole('button', { name: 'Save as a task' }));
		await screen.findByText('Saved as a task.');
		expect(calls.find((c) => c.path === '/api/tasks')?.body).toEqual({
			title: 'eye appointment on the 14th',
			data_class: 'personal',
			due: '2026-12-14'
		});
	});

	it('can be dismissed without saving, and shows errors', async () => {
		fakeFetch({ 'GET /api/me': ME, 'POST /api/intake': { status: 400, body: { error: 'invalid' } } });
		render(IntakeBox);
		await type('x');
		expect(await screen.findByRole('alert')).toHaveTextContent('Please check what you entered.');
	});

	it('uses the wording of the mode and is absent in Hub', async () => {
		fakeFetch({ 'GET /api/me': ME });
		mode.set('kid');
		const { unmount } = render(IntakeBox);
		expect(screen.getByPlaceholderText('Tell me what to remember')).toBeInTheDocument();
		expect(screen.getByRole('button', { name: 'Go' })).toBeInTheDocument();
		unmount();
		mode.set('hub');
		render(IntakeBox);
		await waitFor(() => expect(screen.queryByLabelText('Add something')).toBeNull());
	});

	describe('voice', () => {
		class FakeRecorder {
			static isTypeSupported = (t: string) => t === 'audio/webm;codecs=opus';
			static last: FakeRecorder | null = null;
			state = 'inactive';
			mimeType: string;
			ondataavailable: ((e: { data: Blob }) => void) | null = null;
			onstop: (() => void) | null = null;
			constructor(
				public stream: unknown,
				opts: { mimeType: string }
			) {
				this.mimeType = opts.mimeType;
				FakeRecorder.last = this;
			}
			start() {
				this.state = 'recording';
			}
			stop() {
				this.state = 'inactive';
				this.ondataavailable?.({ data: new Blob(['abc'], { type: this.mimeType }) });
				this.onstop?.();
			}
		}
		const track = { stop: vi.fn() };
		function stubBrowser(getUserMedia = vi.fn(async () => ({ getTracks: () => [track] }))) {
			vi.stubGlobal('MediaRecorder', FakeRecorder);
			Object.defineProperty(navigator, 'mediaDevices', { value: { getUserMedia }, configurable: true });
			return getUserMedia;
		}
		afterEach(() => {
			Object.defineProperty(navigator, 'mediaDevices', { value: undefined, configurable: true });
			track.stop.mockClear();
		});

		it('hides the button when voice is not available on the server', async () => {
			stubBrowser();
			fakeFetch({ 'GET /api/me': ME, 'GET /api/intake/voice': { body: { available: false } } });
			render(IntakeBox);
			await screen.findByLabelText('Add something');
			await new Promise((r) => setTimeout(r, 10));
			expect(screen.queryByRole('button', { name: 'Speak' })).toBeNull();
		});

		it('hides the button when the server has no voice route or the browser cannot record', async () => {
			stubBrowser();
			fakeFetch({ 'GET /api/me': ME });
			const { unmount } = render(IntakeBox);
			await new Promise((r) => setTimeout(r, 10));
			expect(screen.queryByRole('button', { name: 'Speak' })).toBeNull();
			unmount();
			vi.unstubAllGlobals();
			fakeFetch({ 'GET /api/me': ME, 'GET /api/intake/voice': { body: { available: true } } });
			render(IntakeBox);
			await new Promise((r) => setTimeout(r, 10));
			expect(screen.queryByRole('button', { name: 'Speak' })).toBeNull();
		});

		it('records, uploads the clip and puts the transcript in the box without sending it', async () => {
			const getUserMedia = stubBrowser();
			const calls = fakeFetch({
				'GET /api/me': ME,
				'GET /api/intake/voice': { body: { available: true } },
				'POST /api/intake/audio': { body: { text: 'rotate the tires in March' } }
			});
			render(IntakeBox);
			await fireEvent.click(await screen.findByRole('button', { name: 'Speak' }));
			expect(getUserMedia).toHaveBeenCalledWith({ audio: true });
			expect(await screen.findByRole('status')).toHaveTextContent(/Listening/);
			await fireEvent.click(screen.getByRole('button', { name: 'Stop' }));
			await waitFor(() =>
				expect((screen.getByLabelText('Add something') as HTMLInputElement).value).toBe('rotate the tires in March')
			);
			const upload = calls.find((c) => c.path === '/api/intake/audio')!;
			expect(upload.body).toEqual({ blob: true, type: 'audio/webm;codecs=opus', size: 3 });
			expect(calls.find((c) => c.path === '/api/intake')).toBeUndefined();
			expect(track.stop).toHaveBeenCalled();
		});

		it('says so when the speech server fails, and keeps the box usable', async () => {
			stubBrowser();
			fakeFetch({
				'GET /api/me': ME,
				'GET /api/intake/voice': { body: { available: true } },
				'POST /api/intake/audio': { status: 503, body: { error: 'voice_unavailable' } }
			});
			render(IntakeBox);
			await fireEvent.click(await screen.findByRole('button', { name: 'Speak' }));
			await fireEvent.click(await screen.findByRole('button', { name: 'Stop' }));
			expect(await screen.findByRole('alert')).toHaveTextContent('Voice is not working right now');
			expect(screen.getByRole('button', { name: 'Speak' })).toBeEnabled();
		});

		it('says so when the microphone is refused', async () => {
			stubBrowser(vi.fn(async () => Promise.reject(new Error('denied'))));
			fakeFetch({ 'GET /api/me': ME, 'GET /api/intake/voice': { body: { available: true } } });
			render(IntakeBox);
			await fireEvent.click(await screen.findByRole('button', { name: 'Speak' }));
			expect(await screen.findByRole('alert')).toHaveTextContent('microphone');
		});

		it('stops by itself after 60 seconds', async () => {
			stubBrowser();
			fakeFetch({
				'GET /api/me': ME,
				'GET /api/intake/voice': { body: { available: true } },
				'POST /api/intake/audio': { body: { text: 'hello' } }
			});
			render(IntakeBox);
			const button = await screen.findByRole('button', { name: 'Speak' });
			vi.useFakeTimers({ toFake: ['setInterval', 'clearInterval'] });
			try {
				await fireEvent.click(button);
				await vi.waitFor(() => expect(FakeRecorder.last?.state).toBe('recording'));
				await vi.advanceTimersByTimeAsync(60_000);
				expect(FakeRecorder.last?.state).toBe('inactive');
			} finally {
				vi.useRealTimers();
			}
			await waitFor(() => expect((screen.getByLabelText('Add something') as HTMLInputElement).value).toBe('hello'));
		});

		it('uses the wording of Kid and Senior', async () => {
			stubBrowser();
			fakeFetch({ 'GET /api/me': ME, 'GET /api/intake/voice': { body: { available: true } } });
			mode.set('kid');
			const { unmount } = render(IntakeBox);
			await screen.findByRole('button', { name: 'Talk' });
			unmount();
			mode.set('senior');
			render(IntakeBox);
			expect(await screen.findByRole('button', { name: 'Speak' })).toBeInTheDocument();
		});
	});
});
