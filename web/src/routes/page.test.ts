import { render, screen } from '@testing-library/svelte';
import { flushSync } from 'svelte';
import { afterEach, describe, expect, it } from 'vitest';
import { mode } from '#lib/mode.svelte.ts';
import Home from './+page.svelte';
import Settings from './settings/+page.svelte';

afterEach(() => {
	mode.set('standard');
	localStorage.clear();
});

describe('Home', () => {
	it('shows full wording in Standard mode', () => {
		render(Home);
		expect(screen.getByRole('heading', { level: 1, name: 'Home' })).toBeInTheDocument();
		expect(screen.getByText(/No plugins are turned on yet/)).toBeInTheDocument();
	});

	it('shows simple wording in Kid and Senior modes', () => {
		for (const m of ['kid', 'senior'] as const) {
			mode.set(m);
			const { unmount } = render(Home);
			expect(screen.getByText('Nothing here yet.')).toBeInTheDocument();
			unmount();
		}
	});
});

describe('Settings', () => {
	it('changes and remembers the mode', async () => {
		render(Settings);
		screen.getByRole('radio', { name: 'Senior' }).click();
		flushSync();
		expect(mode.current).toBe('senior');
		expect(localStorage.getItem('fa.mode')).toBe('senior');

		mode.current = 'standard';
		mode.load();
		expect(mode.current).toBe('senior');
	});

	it('ignores an unknown saved mode', () => {
		localStorage.setItem('fa.mode', 'admin');
		mode.load();
		expect(mode.current).toBe('standard');
	});
});
