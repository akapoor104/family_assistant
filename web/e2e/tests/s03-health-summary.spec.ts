// Scenario 3: a parent turns on Health Coach, sets sharing to Summary for the
// other parent, and the other parent sees a status line but no details.

import { expect, family, memberPage, pageApi, test } from '../fixtures.ts';

test('Summary sharing shows the other parent a status line and nothing else', async ({ browser }) => {
	const alex = await memberPage(browser, 'alex');
	const a = alex.page;

	// Turn Health Coach on, for herself.
	await a.goto('/settings');
	await a.getByRole('checkbox', { name: 'Health Coach, For me' }).check();
	await expect(a.getByRole('checkbox', { name: 'Health Coach, For me' })).toBeChecked();

	// Use it, so there is something that must stay private: a habit.
	await a.goto('/p/health-coach/home');
	await expect(a.getByRole('heading', { name: 'Health habits' })).toBeVisible();
	if ((await a.getByRole('heading', { name: 'Walking' }).count()) === 0) {
		await a.getByRole('button', { name: /Pick a habit|Add a habit/ }).click();
		await a.getByRole('button', { name: 'Add with these numbers' }).first().click();
		await a.goto('/p/health-coach/home');
	}
	await expect(a.getByRole('heading', { name: 'Walking' })).toBeVisible();

	// Sharing: Summary for Sam only.
	await a.goto('/settings/sharing');
	const health = a.getByRole('group', { name: /^Health Coach/ }).first();
	await health.getByRole('combobox', { name: 'Sam Rivera' }).selectOption('Summary');
	await expect(health.getByRole('combobox', { name: 'Sam Rivera' })).toHaveValue(/summary/i);

	// Sam sees a status line on the Family view.
	const sam = await memberPage(browser, 'sam');
	const s = sam.page;
	await s.goto('/family');
	await expect(s.getByRole('main')).toContainText('Alex Rivera');
	await expect(s.getByRole('main')).toContainText('Health Coach');

	// Opening the screen shows the summary card (a status), not the screen.
	await s.goto(`/p/health-coach/home?subject=${family.ids.alex}`);
	await expect(s.getByRole('main')).toContainText(/habit|track|check-in/i);
	const body = await s.getByRole('main').innerText();
	for (const detail of ['Walking', '20 minutes', 'Pick a habit', 'Add a habit', 'streak']) {
		expect(body).not.toContain(detail);
	}
	await expect(s.getByRole('main').getByRole('button')).toHaveCount(0);

	// The server agrees: Summary level, a status, no screen, and acting is refused.
	const view = await pageApi(s, 'GET', `/api/plugins/health-coach/view/home?subject=${family.ids.alex}`);
	expect(view.status).toBe(200);
	expect(view.body.level).toBe('summary');
	expect(JSON.stringify(view.body)).not.toContain('Walking');
	const act = await pageApi(s, 'POST', `/api/plugins/health-coach/action/add_habit?subject=${family.ids.alex}`, {
		payload: { kind: 'sleep' }
	});
	expect(act.status).toBe(403);

	await alex.context.close();
	await sam.context.close();
});
