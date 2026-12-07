import { fireEvent, render, screen } from '@testing-library/svelte';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { mode } from '#lib/mode.svelte.ts';
import { ME, fakeFetch } from '#lib/test-fetch.ts';
import type { InboxItem, NotifyPrefs } from '#lib/notify.ts';
import Inbox from './Inbox.svelte';
import NotificationSettings from './NotificationSettings.svelte';

afterEach(() => {
	mode.set('standard');
	localStorage.clear();
	vi.unstubAllGlobals();
});

const item = (over: Partial<InboxItem> & Pick<InboxItem, 'id' | 'title'>): InboxItem => ({
	severity: 'info',
	body: '',
	data_class: 'personal',
	source: 'core',
	link: null,
	read: false,
	archived: false,
	created_at: '2026-12-07T09:00:00-08:00',
	...over
});

describe('Inbox', () => {
	it('lists items in full, including sensitive ones', async () => {
		fakeFetch({
			'GET /api/me': ME,
			'GET /api/notifications': {
				body: {
					items: [
						item({
							id: 'ntf_1',
							title: 'Rent due: $2,450',
							body: 'Account is low',
							data_class: 'sensitive',
							severity: 'urgent'
						}),
						item({ id: 'ntf_2', title: 'Pick up Sam', read: true })
					]
				}
			}
		});
		render(Inbox);
		expect(await screen.findByRole('article', { name: 'Rent due: $2,450' })).toBeInTheDocument();
		expect(screen.getByText('Account is low')).toBeInTheDocument();
		expect(screen.getByText('Urgent')).toBeInTheDocument();
		expect(screen.getByText('1 unread')).toBeInTheDocument();
	});

	it('marks an item read and archives it', async () => {
		const calls = fakeFetch({
			'GET /api/me': ME,
			'GET /api/notifications': { body: { items: [item({ id: 'ntf_1', title: 'Hello' })] } },
			'POST /api/notifications/ntf_1/read': { status: 204, body: null },
			'POST /api/notifications/ntf_1/archive': { status: 204, body: null }
		});
		render(Inbox);
		await fireEvent.click(await screen.findByRole('button', { name: 'Mark read' }));
		await vi.waitFor(() =>
			expect(calls.find((c) => c.path.endsWith('/read'))?.body).toEqual({ read: true })
		);
		await fireEvent.click(await screen.findByRole('button', { name: 'Archive' }));
		await vi.waitFor(() =>
			expect(calls.find((c) => c.path.endsWith('/archive'))?.body).toEqual({ archived: true })
		);
	});

	it('uses plainer words in Kid mode and keeps nothing in storage', async () => {
		mode.set('kid');
		localStorage.clear(); // the mode's own remembered choice
		fakeFetch({ 'GET /api/me': ME, 'GET /api/notifications': { body: { items: [] } } });
		render(Inbox);
		expect(await screen.findByText('No messages.')).toBeInTheDocument();
		expect(screen.getByRole('heading', { name: 'Messages' })).toBeInTheDocument();
		expect(localStorage.length).toBe(0);
	});
});

const prefs = (): NotifyPrefs => ({
	channels: { info: [], action_needed: ['push', 'email'], urgent: ['push', 'email'] },
	quiet_hours: { enabled: false, start: '22:00', end: '07:00', urgent_breaks_through: false },
	digest: { enabled: false, time: '08:00' }
});

describe('NotificationSettings', () => {
	it('saves changed preferences', async () => {
		const calls = fakeFetch({
			'GET /api/me': ME,
			'GET /api/notifications/preferences': {
				body: {
					preferences: prefs(),
					channels: { email: true, push: false },
					has_email_address: true
				}
			},
			'PUT /api/notifications/preferences': (c) => ({ body: c.body })
		});
		render(NotificationSettings);
		await fireEvent.click(await screen.findByLabelText('Nice to know by email'));
		await fireEvent.click(screen.getByLabelText(/Send non-urgent email as one message/));
		await fireEvent.click(screen.getByRole('button', { name: 'Save' }));
		await screen.findByText('Saved.');
		const put = calls.find((c) => c.method === 'PUT');
		const body = put?.body as NotifyPrefs;
		expect(body.channels.info).toEqual(['email']);
		expect(body.digest.enabled).toBe(true);
	});

	it('disables email when the server has none and offers no push on a shared device', async () => {
		fakeFetch({
			'GET /api/me': {
				body: { ...ME.body, shared_device: true }
			},
			'GET /api/notifications/preferences': {
				body: {
					preferences: prefs(),
					channels: { email: false, push: true },
					has_email_address: true
				}
			}
		});
		render(NotificationSettings);
		const box = await screen.findByLabelText('Needs action by email');
		expect(box).toBeDisabled();
		expect(screen.getByText(/shared device/)).toBeInTheDocument();
		expect(screen.queryByRole('button', { name: 'Turn on push' })).toBeNull();
	});
});
