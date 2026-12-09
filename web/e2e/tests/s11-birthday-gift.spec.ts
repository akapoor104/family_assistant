// Scenario 11: a birthday is 40 days away; Shopper returns a sourced shortlist
// a few minutes later without the member waiting on a spinner, and no name
// left the server.
//
// The research provider is a fake cloud model (harness/fakes.ts) that records
// the request it receives. The fake clock is moved to the next morning, when
// the Event Planner's daily check publishes the birthday event.

import { apiAs, clock, expect, fakes, family, findTask, memberPage, pageApi, test } from '../fixtures.ts';

const NAME = 'Zephyrine';

/** `YYYY-MM-DD` in the family's time zone, `days` after the fake clock's today. */
async function localDate(days: number): Promise<string> {
	const when = new Date((await clock.now()).getTime() + days * 86_400_000);
	return new Intl.DateTimeFormat('en-CA', { timeZone: 'America/Los_Angeles' }).format(when);
}

test('a birthday 40 days away becomes a sourced gift shortlist, with no name sent', async ({ browser }) => {
	test.setTimeout(120_000);
	await fakes.reset();
	await fakes.set({
		cloudText: 'Three kits suit an eleven-year-old who likes robotics.',
		cloudSources: [['https://example.org/robotics-kits', 'Robotics kit roundup']],
		cloudInputTokens: 1000
	});
	const sam = await apiAs('sam');
	for (const plugin of ['event-planner', 'shopper']) {
		await sam.ok('PUT', `/api/enablement/${plugin}`, { subject: family.ids.sam, on: true });
	}

	// Sam keeps a birthday plan for a niece, 40 days away.
	const date = await localDate(40);
	const year = Number(date.slice(0, 4));
	const { page, context } = await memberPage(browser, 'sam');
	const plan = await pageApi(page, 'POST', `/api/plugins/event-planner/action/add_plan?subject=${family.ids.sam}`, {
		payload: { kind: 'birthday', title: `${NAME}'s party`, who: NAME, date, birth_year: year - 11, lead_days: 60 }
	});
	expect(plan.status, JSON.stringify(plan.body)).toBe(200);

	// Next morning the daily check runs; the birthday event reaches Shopper, which
	// opens a "Choose a gift" task.
	// A whole day first, so a 7:30 run is certain to fall inside the jump.
	await clock.advance(24 * 60);
	await clock.advanceToLocal(8, 0);
	await expect(async () => {
		await clock.tick();
		await expect(await findTask(page, 'Choose a gift')).toBeVisible({ timeout: 1000 });
	}).toPass({ timeout: 30_000, intervals: [1000] });

	// Sam opens the gift need and asks for ideas. The screen answers at once ("Looking...");
	// nobody waits on a spinner.
	await page.goto('/p/shopper/home');
	await page.getByRole('button', { name: /^Gift/ }).first().click();
	await page.getByRole('button', { name: 'Look for ideas' }).click();
	await expect(page.getByText(/Looking for ideas/).first()).toBeVisible();
	await expect(page.getByRole('button', { name: 'Look for ideas' })).toHaveCount(0);

	// The shortlist arrives later, with its source.
	await expect(async () => {
		await page.reload();
		await expect(page.getByText('Robotics kit roundup')).toBeVisible({ timeout: 1000 });
	}).toPass({ timeout: 45_000, intervals: [1000] });
	await expect(page.getByText('Three kits suit an eleven-year-old')).toBeVisible();

	// What the research provider received: a public question about an age, never the name.
	const asked = await fakes.calls('cloud');
	expect(asked).toHaveLength(1);
	const sent = JSON.stringify(asked[0].body);
	expect(sent).toMatch(/11/);
	expect(sent).not.toContain(NAME);
	expect(sent.toLowerCase()).not.toContain(NAME.toLowerCase());
	expect(sent).not.toContain('Sam');
	expect(sent).not.toContain('Rivera');
	await context.close();
});
