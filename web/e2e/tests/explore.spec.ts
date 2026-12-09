import { memberPage, test } from '../fixtures.ts';

test('explore', async ({ browser }) => {
	const { page } = await memberPage(browser, 'alex');
	await page.goto('/p/health-coach/home');
	await page.waitForTimeout(800);
	console.log(await page.locator('main').ariaSnapshot());
	await page.getByRole('button', { name: /Pick a habit|Add a habit/ }).first().click();
	await page.waitForTimeout(800);
	console.log(await page.locator('main').ariaSnapshot());
	await page.getByRole('button', { name: 'Add', exact: true }).first().click();
	await page.waitForTimeout(800);
	console.log(await page.locator('main').ariaSnapshot());
});
