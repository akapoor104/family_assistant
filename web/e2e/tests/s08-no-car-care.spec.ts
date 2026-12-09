// Scenario 8: a family without a car never sees Car Care anywhere in the
// interface. Car Care is installed and approved, but the admin never made it
// available to the family.

import { apiAs, expect, family, memberPage, pageApi, test, type PersonKey } from '../fixtures.ts';

const ROUTES = ['/', '/settings', '/settings/sharing', '/family', '/feed', '/tasks', '/inbox', '/reviews'];

test('Car Care appears nowhere for family members when it is not available', async ({ browser }) => {
	// Sam, an ordinary adult; June, in Senior mode; the pages and the API.
	for (const key of ['sam', 'june'] as PersonKey[]) {
		const { page, context } = await memberPage(browser, key);
		for (const route of ROUTES) {
			await page.goto(route);
			await expect(page.getByRole('main')).toBeVisible();
			// Let the page finish loading what it loads (each route draws a heading).
			await expect(page.getByRole('heading').first()).toBeVisible();
			await expect(page.getByRole('main')).not.toContainText(/car care/i);
		}
		// The plugin list, a screen by address, and its summary are all "not found".
		const list = await pageApi(page, 'GET', '/api/plugins');
		expect(JSON.stringify(list.body)).not.toMatch(/car-care|Car Care/);
		await page.goto('/p/car-care/home');
		await expect(page.getByRole('main')).not.toContainText(/vehicle|car care/i);
		expect((await pageApi(page, 'GET', '/api/plugins/car-care/view/home')).status).toBe(404);
		expect((await pageApi(page, 'GET', `/api/plugins/car-care/summary?subject=${family.ids.sam}`)).status).toBe(404);
		const turnOn = await pageApi(page, 'PUT', '/api/enablement/car-care', { subject: family.ids[key], on: true });
		expect(turnOn.status).toBeGreaterThanOrEqual(400);
		await context.close();
	}

	// The intake box does not route car words to it: it offers a plain task.
	const { page, context } = await memberPage(browser, 'sam');
	await page.getByRole('textbox', { name: 'Add something' }).fill('rotate the tires in March');
	await page.getByRole('button', { name: 'Send' }).click();
	await expect(page.getByText('No helper took this. Save it as a task?')).toBeVisible();
	await expect(page.getByRole('button', { name: 'Save as a task' })).toBeVisible();
	await expect(page.getByText(/car care|vehicle/i)).toHaveCount(0);
	await context.close();

	// The admin is the one place it shows: as something the family does not have yet.
	const alex = await apiAs('alex');
	const admin = await alex.ok('GET', '/api/admin/availability');
	const car = (admin.plugins as { id: string; available: boolean }[]).find((p) => p.id === 'car-care');
	expect(car?.available).toBe(false);
});
