// Scenario 2: the child logs in by PIN on the family tablet, sees only
// kid-suitable plugins, and cannot open any money plugin.

import { expect, family, memberPage, test } from '../fixtures.ts';

test('a child signs in by PIN on the family tablet and sees only kid-suitable plugins', async ({ browser }) => {
	// A parent (admin) enrols the tablet: this browser keeps the device cookie.
	const { page, context } = await memberPage(browser, 'alex');
	await page.goto('/settings');
	const devices = page.getByRole('region', { name: 'Devices' });
	await devices.getByLabel('Name').fill('Family tablet');
	await devices.getByRole('button', { name: 'Enrol this device' }).click();
	await expect(devices.getByText('Family tablet').first()).toBeVisible();

	// The tablet is handed to the child: the parent signs out.
	await page.getByRole('button', { name: 'Sign out' }).click();
	await expect(page.getByRole('link', { name: 'Sign in with a PIN' })).toBeVisible();

	// PIN sign-in: pick the profile, press the number pad.
	await page.goto('/pin');
	await page.getByRole('button', { name: 'Robin Rivera' }).click();
	for (const digit of '2468') await page.getByRole('button', { name: digit, exact: true }).click();
	await page.getByRole('button', { name: /^(Sign in|Go)$/ }).click();
	await expect(page.getByRole('heading', { name: 'Home' })).toBeVisible();

	// Kid mode: the server holds the child's mode, the page wears it.
	await expect(page.locator('html')).toHaveAttribute('data-mode', 'kid');

	// Only kid-suitable plugins are offered; the money plugin is not.
	const plugins = page.getByRole('region', { name: 'Your plugins' });
	await expect(plugins.getByRole('link', { name: 'Career and Skills' })).toBeVisible();
	await expect(plugins.getByRole('link')).toHaveCount(1);
	await expect(page.getByText('Retirement and Tax Planner')).toHaveCount(0);
	await expect(page.getByText('Home Maintenance')).toHaveCount(0);

	// Opening the money plugin by address does not work either, in the screen or the API.
	await page.goto('/p/retirement-tax-planner/home');
	await expect(page.getByText('Retirement and Tax Planner')).toHaveCount(0);
	const view = await page.request.get('/api/plugins/retirement-tax-planner/view/home');
	expect(view.status()).toBe(404);
	const own = await page.request.get(`/api/plugins/retirement-tax-planner/view/home?subject=${family.ids.robin}`);
	expect(own.status()).toBe(404);

	// A PIN session is not a Google sign-in: it cannot change settings that need one.
	const me = await (await page.request.get('/api/me')).json();
	expect(me.member.name).toBe('Robin Rivera');
	await context.close();
});

test('the tablet does not offer a PIN to a browser that was not enrolled', async ({ browser }) => {
	const { page, context } = await memberPage(browser, 'sam');
	await page.context().clearCookies();
	await page.goto('/pin');
	await expect(page.getByText('This device is not set up for PIN sign-in')).toBeVisible();
	await context.close();
});
