// Beyond the twelve scenarios, two screens the suite is expected to drive:
// the castable hub page (read-only, summary level, no member session) and the
// Family view with the feed.

import { expect, memberPage, newContext, test } from '../fixtures.ts';

test('a hub display is set up with a one-time link and shows a read-only household page', async ({ browser }) => {
	const alex = await memberPage(browser, 'alex');
	await alex.page.goto('/settings');
	const displays = alex.page.getByRole('region', { name: 'Hub displays' });
	await displays.getByLabel('Name').fill('Kitchen screen');
	await displays.getByLabel('Household').selectOption({ label: 'Rivera home' });
	await displays.getByRole('button', { name: 'Make set-up link' }).click();
	const link = await displays.getByLabel('Set-up link').inputValue();
	expect(link).toMatch(/\/hub\/enrol#/);

	// The display is a browser with no member session: it opens the link once.
	const tv = await newContext(browser);
	const page = await tv.newPage();
	await page.goto(link);
	await expect(page).toHaveURL(/\/hub$/);
	await expect(page.getByRole('heading', { name: 'Today', exact: true })).toBeVisible();
	await expect(page.getByLabel('Time')).toBeVisible();
	await expect(page.locator('html')).toHaveAttribute('data-mode', 'hub');

	// Read-only: no navigation, no intake box, no buttons that change anything.
	await expect(page.getByRole('navigation')).toHaveCount(0);
	await expect(page.getByRole('textbox')).toHaveCount(0);
	await expect(page.getByRole('main').getByRole('button')).toHaveCount(0);
	// Private details never show: summary level only, generic titles for private tasks.
	await expect(page.getByRole('main')).not.toContainText('Blood pressure');

	// A display is not a member: the rest of the API turns it away.
	expect((await page.request.get('/api/me')).status()).toBe(401);
	expect((await page.request.get('/api/tasks')).status()).toBe(401);

	// The link works once.
	const again = await newContext(browser);
	const second = await again.newPage();
	await second.goto(link);
	await expect(second.getByRole('heading', { name: 'This link did not work' })).toBeVisible();

	await alex.context.close();
	await tv.close();
	await again.close();
});

test('the Family view and the Feed show what others share, and notes reach the right people', async ({ browser }) => {
	const june = await memberPage(browser, 'june');
	const sam = await memberPage(browser, 'sam');

	// June writes a short note to Sam from the Feed.
	await june.page.goto('/feed');
	const write = june.page.getByRole('region', { name: /^(Write a note|Say something)$/ });
	await write.getByLabel('To').selectOption({ label: 'Sam Rivera' });
	await write.getByLabel('Note').fill('Thinking of you all this week.');
	await write.getByRole('button', { name: 'Send' }).click();

	// It arrives in Sam's feed, and only Sam's: Walt does not see it.
	await sam.page.goto('/feed');
	await expect(sam.page.getByRole('main')).toContainText('Thinking of you all this week.');
	const walt = await memberPage(browser, 'walt');
	await walt.page.goto('/feed');
	await expect(walt.page.getByRole('heading', { name: 'Feed' })).toBeVisible();
	await expect(walt.page.getByRole('main')).not.toContainText('Thinking of you all this week.');

	// The Family view lists only what has been shared with the viewer: Walt, in another
	// household, sees nothing of the Rivera family's private plugins.
	await walt.page.goto('/family');
	await expect(walt.page.getByRole('main')).not.toContainText('Health Coach');

	for (const p of [june, sam, walt]) await p.context.close();
});
