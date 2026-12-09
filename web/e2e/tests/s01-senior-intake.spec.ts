// Scenario 1: a grandparent on a tablet in Senior mode says "remind me about my
// eye appointment on the 14th", confirms the card, and the event shows on the
// Nest Hub via Google Calendar.
//
// Typed here (the speech server is faked in the harness and tested by the
// Rust voice tests; headless Chromium has no microphone to press).

import { clock, expect, fakes, memberPage, pageApi, test } from '../fixtures.ts';

const SAID = 'remind me about my eye appointment on the 14th';

test.describe.configure({ mode: 'serial' });

test.beforeAll(async () => {
	await fakes.reset();
});

test('in Senior mode the intake box offers a card and saves the reminder after a confirm', async ({ browser }) => {
	const { page, context } = await memberPage(browser, 'june');

	// Senior mode: large text and the simple wording.
	await expect(page.locator('html')).toHaveAttribute('data-mode', 'senior');
	const size = await page.evaluate(() => parseFloat(getComputedStyle(document.body).fontSize));
	expect(size).toBeGreaterThanOrEqual(16 * 1.3);

	await page.getByRole('textbox', { name: 'Add something' }).fill(SAID);
	await page.getByRole('button', { name: 'Send' }).click();

	// A card to confirm, nothing saved yet.
	await expect(page.getByText('No helper took this. Save it as a task?')).toBeVisible();
	await expect(page.getByText(SAID, { exact: true }).first()).toBeVisible();
	await page.getByRole('button', { name: 'Yes, save it' }).click();
	await expect(page.getByText('Saved as a task.')).toBeVisible();

	// It is in her list.
	await page.goto('/tasks');
	const list = await pageApi(page, 'GET', '/api/tasks?filter=upcoming');
	const today = await pageApi(page, 'GET', '/api/tasks?filter=today');
	const titles = [...list.body.tasks, ...today.body.tasks].map((t: { title: string }) => t.title);
	expect(titles).toContain(SAID);
	await context.close();
});

// PRODUCT GAP: the plain-task offer (fa-intake `task_offer`, lib.rs:224) keeps
// the words as the title and sets no date, so "on the 14th" is not understood,
// the task has no due, and the Google Calendar sync (which mirrors only tasks
// with a due) sends nothing. No plugin claims "eye appointment" either (the
// `checkups` plugin is not built yet). `test.fail` records the gap: it starts
// to fail, and so reports, when the calendar event arrives.
test('the event reaches Google Calendar on the 14th', async ({ browser }) => {
	test.fail();
	const { page, context } = await memberPage(browser, 'june');
	const connect = await pageApi(page, 'POST', '/api/google/connect', { features: ['calendar'] });
	expect(connect.status).toBe(200);
	await page.goto(connect.body.url);
	await expect(page).toHaveURL(/google=connected/);
	await clock.tick();
	await expect
		.poll(
			async () =>
				JSON.stringify(
					(await fakes.calls('google'))
						.filter((c) => c.method === 'POST' && c.path.endsWith('/events'))
						.map((e) => e.body)
				),
			{ timeout: 5000 }
		)
		.toMatch(/-14"/);
	await context.close();
});
