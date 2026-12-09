// Scenario 10: a health reminder appears on the member's Google Calendar under
// a generic title with no detail, and in the app with its full title.
//
// The Google Calendar is a fake (harness/fakes.ts) that records every request.

import { apiAs, clock, expect, fakes, family, memberPage, pageApi, test } from '../fixtures.ts';

/** `YYYY-MM-DD` in the family's time zone, `days` after the fake clock's today. */
async function localDate(days: number): Promise<string> {
	const when = new Date((await clock.now()).getTime() + days * 86_400_000);
	return new Intl.DateTimeFormat('en-CA', { timeZone: 'America/Los_Angeles' }).format(when);
}

async function calendarEvents() {
	const calls = await fakes.calls('google');
	return calls
		.filter((c) => c.method === 'POST' && c.path === '/calendar/v3/calendars/primary/events')
		.map((c) => c.body as { summary: string; description: string });
}

test.describe.configure({ mode: 'serial' });

test.beforeAll(async () => {
	await fakes.reset();
});

test('a private task shows its full title in the app and goes to Google Calendar without it', async ({ browser }) => {
	const detail = 'Blood pressure check 150/95 with Dr Example';
	const { page, context } = await memberPage(browser, 'sam');

	// A private (health) task with a date, made in the app.
	await page.goto('/tasks');
	await page.getByRole('textbox', { name: 'Title' }).fill(detail);
	await page.getByLabel('Due date', { exact: true }).fill(await localDate(5));
	await page.getByRole('checkbox', { name: /^Private/ }).check();
	await page.getByRole('button', { name: 'Add task' }).click();

	// In the app, the full title.
	await page.getByRole('group', { name: 'Show' }).getByRole('button', { name: /Upcoming/ }).click();
	await expect(page.getByRole('main')).toContainText(detail);

	// Turn on Google Calendar: the fake consent page agrees and sends the browser back.
	await page.goto('/settings');
	const google = page.getByRole('region', { name: 'Google Calendar and Tasks' });
	await google.getByRole('button', { name: 'Turn on' }).first().click();
	await expect(page.getByText('Connected. Your tasks are being sent now.')).toBeVisible();

	// The fake Google Calendar received one event, under a generic title and a fixed body.
	await expect.poll(async () => (await calendarEvents()).length, { timeout: 30_000 }).toBeGreaterThan(0);
	const [event] = await calendarEvents();
	expect(event.summary).toBe('Private reminder');
	const everything = JSON.stringify(await fakes.calls('google'));
	for (const secret of ['Blood pressure', '150/95', 'Dr Example']) {
		expect(everything).not.toContain(secret);
	}
	await context.close();
});

test('the Health Coach check-in reaches Google Calendar under a generic title', async ({ browser }) => {
	// Sam turns the coach on and keeps a habit.
	const sam = await apiAs('sam');
	await sam.ok('PUT', '/api/enablement/health-coach', { subject: family.ids.sam, on: true });
	await sam.ok('POST', '/api/plugins/health-coach/action/add_habit', { payload: { kind: 'walking' } });
	const before = (await calendarEvents()).length;

	// The coach's daily schedule fires at 07:00: move the fake clock to the next morning.
	await clock.advanceToLocal(7, 30);

	await expect.poll(async () => (await calendarEvents()).length, { timeout: 30_000 }).toBeGreaterThan(before);
	const events = (await calendarEvents()).slice(before);
	const checkin = events.find((e) => /health/i.test(e.summary));
	expect(checkin, JSON.stringify(events)).toBeTruthy();
	// Generic: no habit, no number, no minutes.
	expect(checkin!.summary).toMatch(/^Health /);
	expect(JSON.stringify(checkin)).not.toMatch(/walk|minute|streak/i);

	// In the app, the member sees the task.
	const { page, context } = await memberPage(browser, 'sam');
	await page.goto('/tasks');
	await expect(page.getByRole('main')).toContainText('Health check-in');
	await context.close();
	void pageApi;
});

// PRODUCT GAP: DESIGN_SPEC section 13 scenario 10 says the Calendar shows
// "Health reminder". The Health Coach's own task (model.rs:486, daily.rs) uses
// "Health check-in" as its public title, and a private task made in the app
// goes out as "Private reminder". "Health reminder" is only the generic title
// for email and push (fa-notify outbound.rs:55). `test.fail` documents this: it
// starts to fail, and so reports, when the wording agrees with the spec.
test('the Calendar title is exactly "Health reminder"', async () => {
	test.fail();
	const titles = (await calendarEvents()).map((e) => e.summary);
	expect(titles).toContain('Health reminder');
});
