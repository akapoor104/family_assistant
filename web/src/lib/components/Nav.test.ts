import { render, screen } from '@testing-library/svelte';
import { describe, expect, it } from 'vitest';
import Nav from './Nav.svelte';

describe('Nav', () => {
	it('links to Home and Settings', () => {
		render(Nav, { path: '/' });
		expect(screen.getByRole('link', { name: 'Home' })).toHaveAttribute('href', '/');
		expect(screen.getByRole('link', { name: 'Settings' })).toHaveAttribute('href', '/settings');
	});

	it('marks only the current page', () => {
		render(Nav, { path: '/settings' });
		expect(screen.getByRole('link', { name: 'Settings' })).toHaveAttribute('aria-current', 'page');
		expect(screen.getByRole('link', { name: 'Home' })).not.toHaveAttribute('aria-current');
	});
});
