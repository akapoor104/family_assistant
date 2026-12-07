import { render, screen, within } from '@testing-library/svelte';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { ME, fakeFetch } from '#lib/test-fetch.ts';
import Family from './Family.svelte';

afterEach(() => vi.unstubAllGlobals());

const card = (subject: string, name: string, plugin: string, level: string, headline: string) => ({
	subject,
	subject_kind: subject.startsWith('h_') ? 'household' : 'member',
	subject_name: name,
	plugin,
	plugin_name: plugin === 'workouts' ? 'Workouts' : 'Home care',
	family: 'f',
	level,
	summary: { status: 'ok', headline, metrics: [{ label: 'This week', value: '3 of 4' }] }
});

const PLUGINS = {
	plugins: [
		{ id: 'workouts', name: 'Workouts', views: [{ id: 'main', title: 'Workouts' }] },
		{ id: 'home-care', name: 'Home care', views: [{ id: 'jobs', title: 'Jobs' }] }
	]
};

describe('Family view', () => {
	it('groups cards by member and household and links only at Full', async () => {
		fakeFetch({
			'GET /api/me': ME,
			'GET /api/plugins': { body: PLUGINS },
			'GET /api/family': {
				body: {
					cards: [
						card('m_ben', 'Ben', 'workouts', 'summary', 'On track'),
						card('m_ben', 'Ben', 'home-care', 'full', 'All good'),
						card('h_cabin', 'Cabin', 'home-care', 'summary', 'Fine')
					]
				}
			}
		});
		render(Family);
		expect(await screen.findByRole('heading', { name: 'Ben' })).toBeInTheDocument();
		expect(screen.getByRole('heading', { name: /Cabin/ })).toBeInTheDocument();
		expect(screen.getByRole('region', { name: 'Workouts, Ben' })).toHaveTextContent('On track');
		expect(screen.getByRole('region', { name: 'Workouts, Ben' })).toHaveTextContent('3 of 4');
		// Summary: no link. Full: link carrying the subject.
		expect(
			within(screen.getByRole('region', { name: 'Workouts, Ben' })).queryByRole('link')
		).toBeNull();
		const link = await within(screen.getByRole('region', { name: 'Home care, Ben' })).findByRole(
			'link',
			{ name: 'Open Home care' }
		);
		expect(link).toHaveAttribute('href', '/p/home-care/jobs?subject=m_ben');
		expect(
			within(screen.getByRole('region', { name: 'Home care, Cabin' })).queryByRole('link')
		).toBeNull();
	});

	it('shows an empty state when nothing is shared', async () => {
		fakeFetch({
			'GET /api/me': ME,
			'GET /api/plugins': { body: PLUGINS },
			'GET /api/family': { body: { cards: [] } }
		});
		render(Family);
		expect(await screen.findByText(/Nothing is shared with you yet/)).toBeInTheDocument();
	});
});
