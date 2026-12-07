import { fireEvent, render, screen, within } from '@testing-library/svelte';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { mode } from '#lib/mode.svelte.ts';
import { fakeFetch, ME } from '#lib/test-fetch.ts';
import type { Task, Today } from '#lib/tasks.ts';
import TasksPage from '../../routes/tasks/+page.svelte';
import TaskItem from './TaskItem.svelte';
import TodayList from './TodayList.svelte';

afterEach(() => {
	mode.set('standard');
	localStorage.clear();
	vi.unstubAllGlobals();
});

const person = (id: string, name: string) => ({ id, name });

const task = (over: Partial<Task> & Pick<Task, 'id' | 'title'>): Task => ({
	state: 'open',
	due: '2000-01-01',
	recurrence: null,
	severity: 'info',
	data_class: 'personal',
	source: 'core',
	assignee: person('m_ana', 'Ana'),
	approver: null,
	requester: null,
	mine: true,
	can_complete: true,
	can_approve: false,
	can_answer: false,
	can_edit: false,
	...over
});

const today = (over: Partial<Today> = {}): Today => ({
	today: [],
	approvals: [],
	requests: [],
	done_today: 0,
	streak_days: 0,
	...over
});

describe('TaskItem', () => {
	it('marks a task done and tells the list to reload', async () => {
		const calls = fakeFetch({
			'GET /api/me': ME,
			'POST /api/tasks/tsk_1/complete': { body: {} }
		});
		const onchange = vi.fn();
		render(TaskItem, { task: task({ id: 'tsk_1', title: 'Water plants' }), onchange, today: '2027-01-01' });
		expect(screen.getByText('Overdue')).toBeInTheDocument();
		await fireEvent.click(screen.getByRole('button', { name: /Mark done/ }));
		await vi.waitFor(() => expect(onchange).toHaveBeenCalled());
		const post = calls.find((c) => c.method === 'POST');
		expect(post?.path).toBe('/api/tasks/tsk_1/complete');
		expect(post?.headers['x-csrf-token']).toBe('tok');
	});

	it('offers approve and send back to the approver', async () => {
		const calls = fakeFetch({
			'GET /api/me': ME,
			'POST /api/tasks/tsk_2/send-back': { body: {} }
		});
		const onchange = vi.fn();
		render(TaskItem, {
			task: task({
				id: 'tsk_2',
				title: 'Clean room',
				state: 'awaiting_approval',
				mine: false,
				assignee: person('m_kit', 'Kit'),
				approver: person('m_ana', 'Ana'),
				can_complete: false,
				can_approve: true
			}),
			onchange
		});
		expect(screen.getByText('for Kit')).toBeInTheDocument();
		expect(screen.getByRole('button', { name: /Approve/ })).toBeInTheDocument();
		await fireEvent.click(screen.getByRole('button', { name: /Send back/ }));
		await vi.waitFor(() => expect(onchange).toHaveBeenCalled());
		expect(calls.some((c) => c.path === '/api/tasks/tsk_2/send-back')).toBe(true);
	});

	it('lets the assignee accept or decline a request', async () => {
		const calls = fakeFetch({ 'GET /api/me': ME, 'POST /api/tasks/tsk_3/decline': { body: {} } });
		render(TaskItem, {
			task: task({
				id: 'tsk_3',
				title: 'Mow',
				state: 'requested',
				requester: person('m_nan', 'Nan'),
				can_complete: false,
				can_answer: true
			}),
			onchange: () => {}
		});
		expect(screen.getByText('Nan asks you to do this')).toBeInTheDocument();
		await fireEvent.click(screen.getByRole('button', { name: /Decline/ }));
		await vi.waitFor(() => expect(calls.some((c) => c.path.endsWith('/decline'))).toBe(true));
	});

	it('shows the server\'s refusal in words', async () => {
		fakeFetch({
			'GET /api/me': ME,
			'POST /api/tasks/tsk_1/complete': { status: 409, body: { error: 'conflict' } }
		});
		render(TaskItem, { task: task({ id: 'tsk_1', title: 'x' }), onchange: () => {} });
		await fireEvent.click(screen.getByRole('button', { name: /Mark done/ }));
		expect(await screen.findByRole('alert')).toBeInTheDocument();
	});

	it('Kid mode uses simple wording; Senior offers one action and More', async () => {
		fakeFetch({ 'GET /api/me': ME });
		const t = task({
			id: 'tsk_4',
			title: 'Homework',
			can_answer: true,
			can_complete: false,
			requester: person('m_nan', 'Nan')
		});
		mode.set('kid');
		const kid = render(TaskItem, { task: t, onchange: () => {} });
		expect(screen.getByRole('button', { name: /Yes, I will/ })).toBeInTheDocument();
		expect(screen.getByRole('button', { name: /No thanks/ })).toBeInTheDocument();
		kid.unmount();

		mode.set('senior');
		render(TaskItem, { task: t, onchange: () => {} });
		expect(screen.getByRole('button', { name: /Yes, I will/ })).toBeInTheDocument();
		expect(screen.queryByRole('button', { name: /No thanks/ })).toBeNull();
		await fireEvent.click(screen.getByRole('button', { name: 'More' }));
		expect(screen.getByRole('button', { name: /No thanks/ })).toBeInTheDocument();
	});

	it('draws no buttons on a read-only display', () => {
		fakeFetch({ 'GET /api/me': ME });
		mode.set('hub');
		render(TaskItem, { task: task({ id: 'tsk_5', title: 'Read only' }), onchange: () => {} });
		expect(screen.getByText('Read only')).toBeInTheDocument();
		expect(screen.queryByRole('button')).toBeNull();
	});
});

describe('TodayList', () => {
	it('shows requests, approvals and due tasks with progress', async () => {
		fakeFetch({
			'GET /api/me': ME,
			'GET /api/tasks/today': {
				body: today({
					today: [task({ id: 'tsk_a', title: 'Pay the water bill' })],
					approvals: [
						task({
							id: 'tsk_b',
							title: 'Feed the cat',
							state: 'awaiting_approval',
							mine: false,
							assignee: person('m_kit', 'Kit'),
							can_complete: false,
							can_approve: true
						})
					],
					requests: [
						task({ id: 'tsk_c', title: 'Pick up Gran', state: 'requested', can_complete: false, can_answer: true })
					],
					done_today: 2,
					streak_days: 3
				})
			}
		});
		render(TodayList);
		expect(await screen.findByText('Pay the water bill')).toBeInTheDocument();
		expect(screen.getByText('Feed the cat')).toBeInTheDocument();
		expect(screen.getByText('Pick up Gran')).toBeInTheDocument();
		expect(screen.getByText('2 done today, 3 days in a row')).toBeInTheDocument();
		expect(screen.getByRole('button', { name: /Accept/ })).toBeInTheDocument();
		expect(screen.getByRole('button', { name: /Approve/ })).toBeInTheDocument();
	});

	it('uses encouraging wording in Kid mode and limits items', async () => {
		mode.set('kid');
		const many = Array.from({ length: 8 }, (_, i) => task({ id: `tsk_${i}`, title: `Chore ${i}` }));
		fakeFetch({
			'GET /api/me': ME,
			'GET /api/tasks/today': { body: today({ today: many, done_today: 1, streak_days: 4 }) }
		});
		render(TodayList);
		expect(await screen.findByText('You finished 1 today, 4 days in a row. Well done!')).toBeInTheDocument();
		// Kid mode shows 5 at a time.
		expect(screen.getAllByRole('listitem')).toHaveLength(5);
		await fireEvent.click(screen.getByRole('button', { name: /Show all \(8\)/ }));
		expect(screen.getAllByRole('listitem')).toHaveLength(8);
	});

	it('says so when nothing is due, and shows nothing when signed out', async () => {
		fakeFetch({ 'GET /api/me': ME, 'GET /api/tasks/today': { body: today() } });
		const a = render(TodayList);
		expect(await screen.findByText('Nothing due today.')).toBeInTheDocument();
		a.unmount();

		fakeFetch({ 'GET /api/tasks/today': { status: 401, body: { error: 'unauthorized' } } });
		const { container } = render(TodayList);
		await vi.waitFor(() => expect(container.querySelector('section')).toBeNull());
	});
});

describe('Tasks screen', () => {
	it('lists tasks, switches tabs and adds a task for a child with approval', async () => {
		const calls = fakeFetch({
			'GET /api/me': {
				body: {
					member: { id: 'm_ana', name: 'Ana', role: 'adult', mode: 'standard' },
					csrf_token: 'tok',
					children: [{ id: 'm_kit', name: 'Kit' }]
				}
			},
			'GET /api/tasks': ({ path }) => ({
				body: {
					tasks: path.includes('filter=done')
						? [task({ id: 'tsk_d', title: 'Old job', state: 'done', can_complete: false })]
						: [task({ id: 'tsk_t', title: 'Today job' })]
				}
			}),
			'POST /api/tasks': { status: 201, body: task({ id: 'tsk_n', title: 'Tidy' }) }
		});
		render(TasksPage);
		expect(await screen.findByText('Today job')).toBeInTheDocument();

		await fireEvent.click(screen.getByRole('button', { name: 'Done' }));
		expect(await screen.findByText('Old job')).toBeInTheDocument();
		expect(calls.some((c) => c.path === '/api/tasks?filter=done&scope=mine')).toBe(true);

		await fireEvent.input(screen.getByLabelText('Title'), { target: { value: 'Tidy room' } });
		await fireEvent.change(screen.getByLabelText('For'), { target: { value: 'm_kit' } });
		await fireEvent.click(screen.getByLabelText('I approve it when it is done'));
		await fireEvent.click(screen.getByRole('button', { name: 'Add task' }));
		await vi.waitFor(() => expect(calls.some((c) => c.method === 'POST')).toBe(true));
		const post = calls.find((c) => c.method === 'POST');
		expect(post?.body).toEqual({ title: 'Tidy room', assignee: 'm_kit', approver: 'm_ana' });
	});

	it('hides the add form on a read-only display', async () => {
		mode.set('hub');
		fakeFetch({
			'GET /api/me': ME,
			'GET /api/tasks': { body: { tasks: [] } }
		});
		render(TasksPage);
		expect(await screen.findByText('No tasks in this list.')).toBeInTheDocument();
		const form = screen.queryByRole('form');
		expect(form).toBeNull();
		expect(within(document.body).queryByLabelText('Title')).toBeNull();
	});
});
