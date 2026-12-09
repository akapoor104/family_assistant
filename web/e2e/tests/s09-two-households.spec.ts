// Scenario 9: the parents' Home Maintenance and the grandparents' Home
// Maintenance hold separate items; neither household sees the other's unless
// it chooses to share.

import { expect, family, memberPage, pageApi, test } from '../fixtures.ts';

const RIVERA_ITEM = 'Rivera upstairs furnace';
const HART_ITEM = 'Hart cellar boiler';

async function addItem(page: import('@playwright/test').Page, name: string) {
	await page.goto('/p/home-maintenance/home');
	await expect(page.getByRole('heading', { name: 'Home maintenance' })).toBeVisible();
	await page.getByRole('textbox', { name: 'Name' }).fill(name);
	await page.getByRole('button', { name: 'Add', exact: true }).click();
	// The plugin opens the new item.
	await expect(page.getByRole('main')).toContainText(name);
}

test('each household keeps its own Home Maintenance items, shared only by choice', async ({ browser }) => {
	const alex = await memberPage(browser, 'alex');
	const june = await memberPage(browser, 'june');
	const walt = await memberPage(browser, 'walt');

	await addItem(alex.page, RIVERA_ITEM);
	// June uses Senior mode, which has no add form on the list (she adds things
	// with the intake box); the same plugin action the form sends adds the item.
	const added = await pageApi(june.page, 'POST', `/api/plugins/home-maintenance/action/add_item?subject=${family.households.hart}`, {
		payload: { kind: 'custom', name: HART_ITEM }
	});
	expect(added.status).toBe(200);

	// June also asks for a reminder with the intake box, and confirms the card.
	await june.page.goto('/');
	await june.page.getByRole('textbox', { name: 'Add something' }).fill('clean the dryer vent in March');
	await june.page.getByRole('button', { name: 'Send' }).click();
	await june.page.getByRole('button', { name: 'Add', exact: true }).click();
	await expect(june.page.getByText('Saved.')).toBeVisible();

	// Each household's list shows its own item and not the other's.
	await alex.page.goto('/p/home-maintenance/home');
	await expect(alex.page.getByRole('main')).toContainText(RIVERA_ITEM);
	await expect(alex.page.getByRole('main')).not.toContainText(HART_ITEM);
	await june.page.goto('/p/home-maintenance/home');
	await expect(june.page.getByRole('main')).toContainText(HART_ITEM);
	await expect(june.page.getByRole('main')).not.toContainText(RIVERA_ITEM);

	// The reminder is the Hart household's too: the parents' tasks do not show it.
	await alex.page.goto('/tasks');
	await expect(alex.page.getByRole('heading', { name: 'Tasks' })).toBeVisible();
	await expect(alex.page.getByRole('main')).not.toContainText('dryer vent');
	await june.page.goto('/tasks');
	await june.page.getByRole('group', { name: 'Show' }).getByRole('button', { name: /Upcoming|Coming up/ }).click();
	await expect(june.page.getByRole('main')).toContainText('dryer vent');

	// A second adult in the household shares the household's list.
	await walt.page.goto('/p/home-maintenance/home');
	await expect(walt.page.getByRole('main')).toContainText(HART_ITEM);

	// Looking at the other household by address gives no item names, only a summary at most.
	const theirs = await pageApi(alex.page, 'GET', `/api/plugins/home-maintenance/view/home?subject=${family.households.hart}`);
	expect(JSON.stringify(theirs.body)).not.toContain(HART_ITEM);
	expect(theirs.body?.level ?? 'hidden').not.toBe('full');
	const ours = await pageApi(june.page, 'GET', `/api/plugins/home-maintenance/view/home?subject=${family.households.rivera}`);
	expect(JSON.stringify(ours.body)).not.toContain(RIVERA_ITEM);
	expect(ours.body?.level ?? 'hidden').not.toBe('full');

	// The grandparents choose to share: Full for the Rivera household.
	await june.page.goto('/settings/sharing');
	const hartHome = june.page.getByRole('region', { name: /^Hart home/ });
	const maintenance = hartHome.getByRole('group', { name: /^Home Maintenance/ });
	await maintenance.getByRole('combobox', { name: 'Rivera home (household)' }).selectOption('Full');
	await expect(maintenance.getByRole('combobox', { name: 'Rivera home (household)' })).toHaveValue(/full/i);

	// Now the parents see the grandparents' item, and the grandparents still do not see theirs.
	const shared = await pageApi(alex.page, 'GET', `/api/plugins/home-maintenance/view/home?subject=${family.households.hart}`);
	expect(shared.status).toBe(200);
	expect(JSON.stringify(shared.body)).toContain(HART_ITEM);
	await alex.page.goto(`/p/home-maintenance/home?subject=${family.households.hart}`);
	await expect(alex.page.getByRole('main')).toContainText(HART_ITEM);
	const stillNot = await pageApi(june.page, 'GET', `/api/plugins/home-maintenance/view/home?subject=${family.households.rivera}`);
	expect(JSON.stringify(stillNot.body)).not.toContain(RIVERA_ITEM);

	for (const p of [alex, june, walt]) await p.context.close();
});
