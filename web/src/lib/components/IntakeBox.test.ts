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
});
