// WCAG 2.1 A/AA checks (axe-core) over every screen, in all four modes.
import { render } from '@testing-library/svelte';
import { tick } from 'svelte';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { mode } from '#lib/mode.svelte.ts';
import { MODES, applyMode, type Mode } from '#lib/modes.ts';
import { fakeFetch } from '#lib/test-fetch.ts';
import { violations } from './axe.ts';
import Home from '../../routes/+page.svelte';
import Tasks from '../../routes/tasks/+page.svelte';
import InboxPage from '../../routes/inbox/+page.svelte';
import FamilyPage from '../../routes/family/+page.svelte';
import FeedPage from '../../routes/feed/+page.svelte';
import ReviewsPage from '../../routes/reviews/+page.svelte';
import Settings from '../../routes/settings/+page.svelte';
import SharingPage from '../../routes/settings/sharing/+page.svelte';
import SystemPage from '../../routes/settings/system/+page.svelte';
import BudgetPage from '../../routes/settings/budget/+page.svelte';
import PinPage from '../../routes/pin/+page.svelte';
import HubPage from '../../routes/hub/+page.svelte';
import HubEnrolPage from '../../routes/hub/enrol/+page.svelte';
import View from '#lib/view/View.svelte';
import everyComponent from '#lib/view/samples/every-component.json';
import vehicles from '#lib/view/samples/vehicles.json';
import type { Component, ViewHandlers } from '#lib/view/types.ts';
import IntakeBox from '#lib/components/IntakeBox.svelte';
import FeedbackStrip from '#lib/components/FeedbackStrip.svelte';
import PluginScreen from '#lib/components/PluginScreen.svelte';
import { ROUTES } from './fixtures.ts';

afterEach(() => {
	mode.set('standard');
	localStorage.clear();
	document.documentElement.removeAttribute('data-mode');
	vi.unstubAllGlobals();
});

async function settle() {
	for (let i = 0; i < 5; i++) {
		await new Promise((r) => setTimeout(r, 5));
		await tick();
	}
}

const screens: [string, unknown, object?][] = [
	['Home', Home],
	['Tasks', Tasks],
	['Inbox', InboxPage],
	['Family', FamilyPage],
	['Feed', FeedPage],
	['Reviews', ReviewsPage],
	['Settings', Settings],
	['Sharing', SharingPage],
	['System', SystemPage],
	['Budget', BudgetPage],
	['PIN login', PinPage],
	['Hub', HubPage],
	['Hub enrol', HubEnrolPage],
	['Intake box', IntakeBox],
	['Feedback strip', FeedbackStrip, { plugin: 'template', view: 'home' }],
	['Plugin screen', PluginScreen, { plugin: 'template', view: 'home' }]
];

const handlers: ViewHandlers = {
	action: async () => {},
	navigate: () => {},
	upload: async (f: File) => ({ id: 'fil_01JGALLERY0000000000000000', name: f.name, type: f.type, size: f.size }),
	fileUrl: () => '#'
};

/** Headings in a screen: one h1, and no level skipped on the way down. */
export function headingProblems(container: Element): string[] {
	const levels = [...container.querySelectorAll('h1,h2,h3,h4,h5,h6')].map((h) => Number(h.tagName[1]));
	const problems: string[] = [];
	if (levels.filter((l) => l === 1).length > 1) problems.push('more than one h1');
	let prev = 0;
	for (const l of levels) {
		if (l > prev + 1 && prev !== 0) problems.push(`h${prev} followed by h${l}`);
		prev = l;
	}
	return problems;
}

describe.each(MODES)('axe, %s mode', (m: Mode) => {
	it.each(screens)('%s has no WCAG A/AA violations', async (_name, component, props) => {
		fakeFetch(ROUTES);
		mode.set(m);
		applyMode(document.documentElement, m);
		const { container } = render(component as never, props as never);
		await settle();
		console.log('LEN', _name, m, container.textContent?.length, container.textContent?.slice(0,60));
		expect(await violations(container)).toEqual([]);
		expect(headingProblems(container)).toEqual([]);
	}, 30000);

	it.each([
		['every component', everyComponent],
		['vehicles', vehicles]
	])('renderer sample "%s" has no WCAG A/AA violations', async (_name, view) => {
		mode.set(m);
		applyMode(document.documentElement, m);
		const { container } = render(View, { view: view as Component, mode: m, handlers });
		await settle();
		expect(await violations(container)).toEqual([]);
		expect(headingProblems(container)).toEqual([]);
	}, 30000);
});
