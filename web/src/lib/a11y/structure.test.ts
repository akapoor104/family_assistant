// Structure checks that axe cannot make on a single component: the page shell
// (landmarks, skip link, language) and the form error wiring.
import { fireEvent, render, screen } from '@testing-library/svelte';
import { createRawSnippet } from 'svelte';
import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { mode } from '#lib/mode.svelte.ts';
import { ME, fakeFetch } from '#lib/test-fetch.ts';
import View from '#lib/view/View.svelte';
import type { Component, ViewHandlers } from '#lib/view/types.ts';
import Layout from '../../routes/+layout.svelte';
import { violations } from './axe.ts';

afterEach(() => {
	mode.set('standard');
	localStorage.clear();
	vi.unstubAllGlobals();
});

const children = createRawSnippet(() => ({ render: () => '<h1>Page</h1>' }));

describe('page shell', () => {
	it('declares the language, and has a skip link, a header, a nav and one main', async () => {
		const html = readFileSync(join(__dirname, '../../app.html'), 'utf8');
		expect(html).toMatch(/<html lang="en"/);
		fakeFetch({ 'GET /api/me': ME });
		const { container } = render(Layout, { children });
		await vi.waitFor(() => expect(screen.getByRole('region', { name: 'Intake' })).toBeInTheDocument());
		const skip = screen.getByRole('link', { name: 'Skip to main content' });
		expect(skip).toHaveAttribute('href', '#main');
		// The skip link is the first thing Tab reaches.
		expect(container.querySelector('a, button, input')).toBe(skip);
		expect(container.querySelectorAll('main#main')).toHaveLength(1);
		expect(screen.getByRole('banner')).toBeInTheDocument();
		expect(screen.getByRole('navigation', { name: 'Main' })).toBeInTheDocument();
		expect(await violations(container)).toEqual([]);
	});
});

describe('form errors', () => {
	const handlers: ViewHandlers = { action: async () => {}, navigate: () => {} };
	const form = {
		type: 'page',
		title: 'Vehicles',
		children: [
			{
				type: 'form',
				title: 'Add a vehicle',
				action: 'add',
				fields: [
					{ name: 'make', label: 'Make', kind: 'text', required: true, help: 'The maker.' },
					{ name: 'note', label: 'Note', kind: 'text' }
				]
			}
		]
	};

	it('points the missing field at the message, after its own help', async () => {
		render(View, { view: form as Component, mode: 'standard', handlers });
		await fireEvent.click(screen.getByRole('button', { name: 'Save' }));
		const problem = await screen.findByRole('alert');
		const make = screen.getByLabelText(/Make/);
		expect(make).toHaveAttribute('aria-invalid', 'true');
		expect(make.getAttribute('aria-describedby')).toMatch(new RegExp(`help ${problem.id}$`));
		expect(screen.getByLabelText('Note')).not.toHaveAttribute('aria-invalid');
		await fireEvent.input(make, { target: { value: 'Subaru' } });
		await fireEvent.click(screen.getByRole('button', { name: 'Save' }));
		expect(screen.queryByRole('alert')).toBeNull();
		expect(make).not.toHaveAttribute('aria-invalid');
	});
});
