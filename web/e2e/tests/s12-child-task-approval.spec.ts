// Scenario 12: the child marks a practice task done; it shows as awaiting
// approval until a guardian confirms, and the guardian's cheer appears in the
// child's feed.

import { childOnTablet, expect, family, findTask, memberPage, test } from '../fixtures.ts';

const TITLE = 'Practice scales for 15 minutes';

test('a child finishes a practice task, a guardian approves it and cheers', async ({ browser }) => {
	// A guardian sets the task for the child and asks to approve it. (Own browser,
	// separate from the tablet below.)
	const guardian = await memberPage(browser, 'alex');
	const g = guardian.page;
	await g.goto('/tasks');
	await g.getByRole('textbox', { name: 'Title' }).fill(TITLE);
	await g.getByRole('main').getByRole('combobox').selectOption({ label: 'Robin Rivera' });
	await g.getByRole('checkbox', { name: 'I approve it when it is done' }).check();
	await g.getByRole('button', { name: 'Add task' }).click();
	await findTask(g, TITLE, /^Children$/);

	// On the family tablet the child signs in by PIN and sees it.
	const tablet = await childOnTablet(browser);
	const c = tablet.page;
	const mine = await findTask(c, TITLE);

	// The child marks it done. It is not done yet: it waits for the guardian.
	await mine.getByRole('button', { name: /^Done!/ }).click();
	await expect(mine).toContainText('Waiting for Alex Rivera to check');
	await expect(mine.getByRole('button', { name: /^Done!/ })).toHaveCount(0);

	// The guardian sees it needs approval and approves.
	const theirs = await findTask(g, TITLE, /^Children$/);
	await expect(theirs).toContainText('Waiting for Alex Rivera to approve');
	await theirs.getByRole('button', { name: /^Approve/ }).click();
	await expect(theirs.getByRole('button', { name: /^Approve/ })).toHaveCount(0);

	// The child sees it as finished.
	await c.goto('/tasks');
	await c.getByRole('group', { name: 'Show' }).getByRole('button', { name: /^(Done|Finished)$/ }).click();
	await expect(c.getByRole('listitem').filter({ hasText: TITLE })).toContainText(/All done|Done/);

	// The guardian cheers the child on, on the child's own screen (shown at Full to a guardian).
	await g.goto(`/p/career-skill-coach/home?subject=${family.ids.robin}`);
	await expect(g.getByRole('heading', { name: 'Leave a comment or a cheer' })).toBeVisible();
	await g.getByRole('button', { name: 'Cheer', exact: true }).click();
	await expect(g.getByText('Alex Rivera cheered')).toBeVisible();

	// The cheer is in the child's feed, in the child's words-simple mode.
	await c.goto('/feed');
	const feed = c.getByRole('main');
	await expect(feed).toContainText('Alex Rivera');
	await expect(feed).toContainText(/cheer/i);

	await guardian.context.close();
	await tablet.context.close();
});
