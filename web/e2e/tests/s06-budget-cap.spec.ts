// Scenario 6: the monthly AI budget reaches its cap; hosted AI stops, the admin
// is told, and plugins keep working in reduced form.
//
// The hosted model is a fake cloud model (harness/fakes.ts) that reports how
// many tokens each call used. At the price pack's rate, the first research
// answer costs more than the whole month's cap (this stack's cap is $1). The
// server's intake routing never sends a member's own words to a hosted model
// (they are personal), so research on a public question is the hosted spend.

import { apiAs, expect, fakes, family, memberPage, test } from '../fixtures.ts';
import type { Page } from '@playwright/test';

test.describe.configure({ mode: 'serial' });

test.beforeAll(async () => {
	await fakes.reset();
	const sam = await apiAs('sam');
	await sam.ok('PUT', '/api/enablement/shopper', { subject: family.ids.sam, on: true });
});

// The cap is the whole stack's for the month: an admin raises it again so the
// scenarios after this one (the hosted research in scenario 11) can run.
test.afterAll(async () => {
	const alex = await apiAs('alex');
	await alex.ok('PUT', '/api/admin/ai/budget', { family_usd: 1000, research_usd: 500 });
	await fakes.reset();
});

/** Watches the price of `item` through the intake box and opens it. */
async function watch(page: Page, item: string) {
	await page.goto('/');
	await page.getByRole('textbox', { name: 'Add something' }).fill(`watch the price of a ${item}, target 30`);
	await page.getByRole('button', { name: 'Send' }).click();
	await page.getByRole('region', { name: 'Intake' }).getByRole('button', { name: 'Add', exact: true }).click();
	await expect(page.getByText('Saved.')).toBeVisible();
	await page.goto('/p/shopper/home');
	await page.getByRole('button', { name: item }).first().click();
	await expect(page.getByRole('heading', { name: item })).toBeVisible();
}

test('when the budget is used up, hosted AI stops, the admin is told and plugins carry on', async ({ browser }) => {
	await fakes.set({
		cloudInputTokens: 600_000,
		cloudText: 'Two models are well reviewed and often discounted.',
		cloudSources: [['https://example.org/kettle-review', 'Kettle review']]
	});
	const sam = await memberPage(browser, 'sam');
	const s = sam.page;

	// First research: the hosted model answers, and its usage takes the whole cap.
	await watch(s, 'electric kettle');
	await s.getByRole('button', { name: 'Look for ideas' }).click();
	await expect.poll(async () => (await fakes.calls('cloud')).length, { timeout: 30_000 }).toBe(1);
	// The answer arrives later, with its source, without the member waiting on it.
	await expect(async () => {
		await s.reload();
		await expect(s.getByText('Kettle review')).toBeVisible({ timeout: 1000 });
	}).toPass({ timeout: 30_000, intervals: [1000] });

	// The admin sees the budget is used up, and was told in the inbox.
	const alex = await memberPage(browser, 'alex');
	const a = alex.page;
	await a.goto('/settings/budget');
	await expect(a.getByRole('alert').filter({ hasText: 'budget is used up' })).toBeVisible();
	await expect(a.getByTestId('ai-reason')).toContainText('Online AI is off until next month');
	await a.goto('/inbox');
	await expect(a.getByRole('main')).toContainText('AI budget: limit reached');

	// Hosted AI is off: a second research request gets no hosted call, says so plainly,
	// and the plugin still works by hand.
	await watch(s, 'toaster oven');
	await s.getByRole('button', { name: 'Look for ideas' }).click();
	// The request is accepted and answered later: the budget gate says no, and the
	// need says so in plain words. No hosted call is made.
	await expect(async () => {
		await s.reload();
		await expect(s.getByText('Research is not available right now')).toBeVisible({ timeout: 1000 });
	}).toPass({ timeout: 30_000, intervals: [1000] });
	expect((await fakes.calls('cloud')).length).toBe(1);
	await s.getByRole('spinbutton', { name: 'Price', exact: true }).fill('29');
	await s.getByRole('textbox', { name: 'Where' }).fill('Example Store');
	await s.getByRole('button', { name: 'Save price' }).click();
	await expect(s.getByText('Example Store').first()).toBeVisible();

	await sam.context.close();
	await alex.context.close();
});
