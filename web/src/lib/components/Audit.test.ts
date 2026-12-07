import { fireEvent, render, screen } from '@testing-library/svelte';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { ME, fakeFetch } from '#lib/test-fetch.ts';
import Audit from './Audit.svelte';

afterEach(() => vi.unstubAllGlobals());

const e = (id: number, extra = {}) => ({
	id,
	at: '2026-12-05T09:00:00+00:00',
	actor: { id: 'm_ben', name: 'Ben' },
	action: 'view',
	via: 'guardian',
	plugin: 'notes',
	detail: 'main',
	...extra
});

describe('Audit', () => {
	it('shows plain-language entries and pages with next_before', async () => {
		const calls = fakeFetch({
			'GET /api/me': ME,
			'GET /api/plugins': { body: { plugins: [{ id: 'notes', name: 'Notes', views: [] }] } },
			'GET /api/audit': (call) =>
				call.path.includes('before=7')
					? { body: { subject: 'm_ana', next_before: null, entries: [e(6, { actor: null, action: 'sharing_changed', via: null, detail: 'm_ben=full' })] } }
					: { body: { subject: 'm_ana', next_before: 7, entries: [e(8), e(7, { action: 'file_open', via: 'delegate' })] } }
		});
		render(Audit, { subject: 'm_ana', title: 'Who looked at my data' });
		expect(await screen.findByRole('heading', { name: 'Who looked at my data' })).toBeInTheDocument();
		expect(await screen.findAllByText('Ben')).toHaveLength(2);
		expect(screen.getByText(/Looked at Notes/)).toBeInTheDocument();
		expect(screen.getByText(/Opened a file in Notes/)).toBeInTheDocument();
		expect(screen.getByText('(as a parent)')).toBeInTheDocument();
		expect(screen.getByText('(as a helper)')).toBeInTheDocument();
		expect(calls.find((c) => c.path.startsWith('/api/audit'))?.path).toContain('subject=m_ana');

		await fireEvent.click(screen.getByRole('button', { name: 'Show older' }));
		expect(await screen.findByText('The system')).toBeInTheDocument();
		expect(screen.getByText(/Changed sharing for/)).toBeInTheDocument();
		expect(calls.some((c) => c.path.includes('before=7'))).toBe(true);
		expect(screen.queryByRole('button', { name: 'Show older' })).toBeNull();
	});

	it('says so when nobody has looked', async () => {
		fakeFetch({
			'GET /api/me': ME,
			'GET /api/audit': { body: { subject: 'm_ana', next_before: null, entries: [] } }
		});
		render(Audit, { subject: 'm_ana', title: 'Who looked at my data' });
		expect(await screen.findByText(/Nobody has looked at this yet/)).toBeInTheDocument();
	});
});
