// Tasks API (schemas/api.openapi.yaml, WP-2.5).
import { getJson, postJson, deleteJson, type NameRef } from './api.ts';

export type TaskState = 'requested' | 'open' | 'awaiting_approval' | 'done' | 'declined';

export interface Task {
	id: string;
	/** The real title for the assignee and owner; the public title for anyone else. */
	title: string;
	state: TaskState;
	/** A date (`2027-01-31`) or a timestamp with offset. */
	due: string | null;
	recurrence: string | null;
	severity: 'info' | 'action_needed' | 'urgent';
	data_class: 'public' | 'personal' | 'sensitive';
	source: string | null;
	assignee: NameRef;
	approver: NameRef | null;
	requester: NameRef | null;
	mine: boolean;
	completed_at?: string | null;
	can_complete: boolean;
	can_approve: boolean;
	can_answer: boolean;
	can_edit: boolean;
}

export interface Today {
	today: Task[];
	approvals: Task[];
	requests: Task[];
	done_today: number;
	streak_days: number;
}

export type Filter = 'today' | 'upcoming' | 'done' | 'requests';
export type Scope = 'mine' | 'children' | 'created';

export interface NewTask {
	title: string;
	due?: string;
	recurrence?: string;
	assignee?: string;
	approver?: string;
	data_class?: 'public' | 'personal' | 'sensitive';
	public_title?: string;
}

export const getToday = () => getJson<Today>('/api/tasks/today');

export async function listTasks(filter: Filter, scope: Scope = 'mine'): Promise<Task[]> {
	return (await getJson<{ tasks: Task[] }>(`/api/tasks?filter=${filter}&scope=${scope}`)).tasks;
}

export const createTask = (body: NewTask) => postJson<Task>('/api/tasks', body);
export const deleteTask = (id: string) => deleteJson<void>(`/api/tasks/${encodeURIComponent(id)}`);

export type TaskAction = 'complete' | 'approve' | 'send-back' | 'accept' | 'decline';

export const actOnTask = (id: string, action: TaskAction) =>
	postJson<Task>(`/api/tasks/${encodeURIComponent(id)}/${action}`);

/** The calendar date of a due (`2027-01-31` or `2027-01-31T09:00:00-05:00`), as written. */
export function dueDate(due: string | null): string | null {
	return due ? due.slice(0, 10) : null;
}

/** Words for when a task is due, relative to `today` (`YYYY-MM-DD` in the family's zone). */
export function dueLabel(due: string | null, today: string): string {
	const d = dueDate(due);
	if (!d) return '';
	if (d < today) return 'Overdue';
	if (d === today) return 'Today';
	return `Due ${d}`;
}

/** Today's date as `YYYY-MM-DD` in the browser's zone. */
export function todayIso(now = new Date()): string {
	const p = (n: number) => String(n).padStart(2, '0');
	return `${now.getFullYear()}-${p(now.getMonth() + 1)}-${p(now.getDate())}`;
}
