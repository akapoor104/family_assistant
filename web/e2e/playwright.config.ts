import { defineConfig, devices } from '@playwright/test';
import { SERVER_PORT, SERVER_URL } from './harness/ports.ts';

// One server, one seeded family, scenarios run one after another (they share
// the server's state, and the fake clock is shared too).
export default defineConfig({
	testDir: './tests',
	outputDir: './test-results',
	fullyParallel: false,
	workers: 1,
	retries: 0,
	timeout: 60_000,
	expect: { timeout: 10_000 },
	reporter: process.env.CI
		? [['list'], ['html', { open: 'never', outputFolder: 'playwright-report' }]]
		: 'list',
	use: {
		baseURL: SERVER_URL,
		trace: 'retain-on-failure',
		screenshot: 'only-on-failure',
		...devices['Desktop Chrome']
	},
	projects: [{ name: 'chromium', use: { browserName: 'chromium' } }],
	webServer: {
		// The stack: fakes, the test-only fa-server and the seeded family.
		command: 'node e2e/harness/serve.ts',
		cwd: '..',
		url: `http://127.0.0.1:${Number(process.env.FA_E2E_READY_PORT ?? SERVER_PORT + 3)}`,
		reuseExistingServer: !process.env.CI && !!process.env.FA_E2E_REUSE,
		timeout: 180_000,
		stdout: 'pipe',
		stderr: 'pipe',
		gracefulShutdown: { signal: 'SIGTERM', timeout: 10_000 }
	}
});
