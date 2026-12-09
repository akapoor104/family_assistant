// Structure checks that axe cannot make on a single component: the page shell
// (landmarks, skip link, language) and the form error wiring.
import { fireEvent, render, screen } from '@testing-library/svelte';
import { createRawSnippet } from 'svelte';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { mode } from '#lib/mode.svelte.ts';
import { ME, fakeFetch } from '#lib/test-fetch.ts';
import View from '#lib/view/View.svelte';
import type { Component, ViewHandlers } from '#lib/view/types.ts';
import html from '../../app.html?raw';
import Members from '#lib/components/Members.svelte';
import { ROUTES } from './fixtures.ts';
import { MODES } from '#lib/modes.ts';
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

describe('delete-member dialog', () => {
	it.each(MODES.filter((m) => m !== 'hub'))('%s: traps focus, closes on Escape and gives focus back', async (m) => {
		fakeFetch(ROUTES);
		mode.set(m);
		const { container } = render(Members);
		const opener = await screen.findByRole('button', { name: 'Delete Nan' });
		opener.focus();
		await fireEvent.click(opener);
		const dialog = await screen.findByRole('alertdialog', { name: 'Delete Nan?' });
		// Focus moved in, to the first control.
		await vi.waitFor(() => expect(dialog.contains(document.activeElement)).toBe(true));
		expect(await violations(container)).toEqual([]);
		// Tab from the last control wraps to the first; Shift+Tab from the first wraps to the last.
		const buttons = [...dialog.querySelectorAll<HTMLElement>('input, button:not([disabled])')];
		const last = buttons[buttons.length - 1];
		last.focus();
		await fireEvent.keyDown(last, { key: 'Tab' });
		expect(document.activeElement).toBe(buttons[0]);
		await fireEvent.keyDown(buttons[0], { key: 'Tab', shiftKey: true });
		expect(document.activeElement).toBe(last);
		await fireEvent.keyDown(last, { key: 'Escape' });
		await vi.waitFor(() => expect(screen.queryByRole('alertdialog')).toBeNull());
		expect(document.activeElement).toBe(opener);
	});
});
