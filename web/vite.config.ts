import adapter from '@sveltejs/adapter-static';
import { sveltekit } from '@sveltejs/kit/vite';
import { svelteTesting } from '@testing-library/svelte/vite';
import { defineConfig } from 'vitest/config';

export default defineConfig({
	plugins: [
		sveltekit({
			// Static files served by fa-server. Every route is prerendered as an
			// empty shell; 200.html is the fallback fa-server returns for any other
			// non-API path, so client-side routes added later still load.
			adapter: adapter({ pages: 'build', assets: 'build', fallback: '200.html' })
		}),
		svelteTesting()
	],
	test: {
		environment: 'jsdom',
		include: ['src/**/*.test.ts'],
		setupFiles: ['./vitest-setup.ts']
	}
});
