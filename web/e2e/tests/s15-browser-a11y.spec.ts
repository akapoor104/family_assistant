// The browser checks that jsdom cannot make (DECISIONS 842, 844 and the
// "manual checks in a real browser" open item), run in real Chromium over
// every screen in Standard, Senior and Kid mode:
//
// - colour contrast as drawn (axe's `color-contrast`, which needs layout);
// - reflow: no sideways scrolling at 320 CSS px wide (page zoom 400% on a
//   1280 px window, or 200% on a 640 px one);
// - the browser's own text size at 200% (Chromium's default font size, the
//   setting a reader changes): the page and plugin screens grow, and still
//   do not scroll sideways at phone width;
// - keyboard: Tab reaches every control, and each stop shows a focus ring;
// - touch targets: buttons, fields and stand-alone links 44 px or more;
// - forced colours (emulated): the current page and focus stay visible.
//
// A screen reader is still a manual check (VoiceOver, TalkBack, NVDA).

import { createRequire } from 'node:module';
import type { Page } from '@playwright/test';
import { childOnTablet, expect, memberPage, test } from '../fixtures.ts';

const AXE = createRequire(import.meta.url).resolve('axe-core/axe.min.js');

/** Screens each adult opens; plugin screens go through the shared renderer. */
const ADULT_SCREENS = [
	'/',
	'/tasks',
	'/inbox',
	'/family',
	'/feed',
	'/reviews',
	'/settings',
	'/settings/sharing',
	'/p/home-maintenance/home',
	'/p/health-coach/home',
	'/p/shopper/home'
];
const ADMIN_SCREENS = ['/settings/system', '/settings/budget'];

async function open(page: Page, path: string) {
	await page.goto(path);
	await expect(page.getByRole('main')).toBeVisible();
	// Let the screen load its data (spinners say "Loading…").
	await expect(page.getByText('Loading…')).toHaveCount(0, { timeout: 10_000 });
}

/** Contrast failures as drawn, as "selector: ratio" lines. */
async function contrast(page: Page): Promise<string[]> {
	await page.addScriptTag({ path: AXE });
	return page.evaluate(async () => {
		// eslint-disable-next-line @typescript-eslint/no-explicit-any
		const axe = (window as any).axe;
		const r = await axe.run(document, { runOnly: ['color-contrast'] });
		// eslint-disable-next-line @typescript-eslint/no-explicit-any
		return r.violations.flatMap((v: any) =>
			// eslint-disable-next-line @typescript-eslint/no-explicit-any
			v.nodes.map((n: any) => `${n.target.join(' ')}: ${n.any[0]?.message ?? v.id}`)
		);
	});
}

/**
 * What sticks out past the right edge: the innermost elements wider than the
 * window, as "tag.class (right edge)". Empty when nothing scrolls sideways.
 */
const sideways = (page: Page) =>
	page.evaluate(() => {
		const edge = document.documentElement.clientWidth;
		if (document.documentElement.scrollWidth - edge <= 1) return [];
		const out: string[] = [];
		for (const el of document.body.querySelectorAll<HTMLElement>('*')) {
			const r = el.getBoundingClientRect();
			if (r.right <= edge + 1 || r.width === 0) continue;
			// Innermost only: skip an element whose child also sticks out.
			const child = [...el.children].some((c) => c.getBoundingClientRect().right > edge + 1);
			if (child) continue;
			const cls = typeof el.className === 'string' ? el.className.split(' ').filter((c) => !c.startsWith('svelte-'))[0] : '';
			out.push(`${el.tagName.toLowerCase()}${cls ? '.' + cls : ''} "${(el.textContent ?? '').trim().slice(0, 30)}" (${Math.round(r.right)})`);
			if (out.length >= 5) break;
		}
		return out.length ? out : [`page ${document.documentElement.scrollWidth}px`];
	});

/** Controls that are smaller than `min` px in either direction, as descriptions. */
async function smallTargets(page: Page, min: number): Promise<string[]> {
	return page.evaluate((min) => {
		const out: string[] = [];
		const els = document.querySelectorAll<HTMLElement>(
			'main button, main select, main input:not([type=hidden]), main textarea, main a[href], nav a[href], nav button'
		);
		for (const el of els) {
			const box = el.getBoundingClientRect();
			if (box.width === 0 || box.height === 0) continue;
			// A link inside a sentence is exempt (WCAG 2.5.8): its line is its size.
			if (el.tagName === 'A' && el.closest('p, li > span, td') && !el.closest('nav')) continue;
			// A checkbox or radio counts with its label, which is the target.
			const target =
				el instanceof HTMLInputElement && (el.type === 'checkbox' || el.type === 'radio')
					? (el.closest('label') ?? el)
					: el;
			const b = target.getBoundingClientRect();
			if (b.height + 0.5 < min || b.width + 0.5 < min) {
				const name = (el.getAttribute('aria-label') ?? el.textContent ?? el.getAttribute('name') ?? '').trim();
				out.push(`${el.tagName.toLowerCase()} "${name.slice(0, 40)}" ${Math.round(b.width)}x${Math.round(b.height)}`);
			}
		}
		return out;
	}, min);
}

/** Tabs through the page: every stop it reaches and whether a focus ring shows. */
async function tabWalk(page: Page): Promise<{ stops: number; unseen: string[] }> {
	await page.evaluate(() => (document.activeElement as HTMLElement | null)?.blur());
	await page.locator('body').focus();
	const seen = new Set<string>();
	const unseen: string[] = [];
	for (let i = 0; i < 200; i++) {
		await page.keyboard.press('Tab');
		const stop = await page.evaluate(() => {
			const el = document.activeElement as HTMLElement | null;
			if (!el || el === document.body) return null;
			const path: string[] = [];
			for (let e: Element | null = el; e && e !== document.body; e = e.parentElement) {
				path.unshift(`${e.tagName}:${Array.prototype.indexOf.call(e.parentElement?.children ?? [], e)}`);
			}
			const s = getComputedStyle(el);
			const ring =
				(s.outlineStyle !== 'none' && parseFloat(s.outlineWidth) >= 2) ||
				(s.boxShadow !== 'none' && s.boxShadow !== '');
			const name = (el.getAttribute('aria-label') ?? el.textContent ?? '').trim().slice(0, 40);
			return { key: path.join('/'), ring, name: `${el.tagName.toLowerCase()} "${name}"` };
		});
		if (!stop || seen.has(stop.key)) break;
		seen.add(stop.key);
		if (!stop.ring) unseen.push(stop.name);
	}
	return { stops: seen.size, unseen };
}

/** Every check on the screens, at a desktop width and at 320 px. */
async function checkScreens(page: Page, screens: string[], touch: number) {
	for (const path of screens) {
		await page.setViewportSize({ width: 1280, height: 900 });
		await open(page, path);
		expect.soft(await contrast(page), `contrast on ${path}`).toEqual([]);
		const walk = await tabWalk(page);
		expect.soft(walk.stops, `Tab stops on ${path}`).toBeGreaterThan(0);
		expect.soft(walk.unseen, `focus ring on ${path}`).toEqual([]);
		expect.soft(await smallTargets(page, touch), `touch targets on ${path}`).toEqual([]);

		await page.setViewportSize({ width: 320, height: 800 });
		await open(page, path);
		expect.soft(await sideways(page), `sideways scroll at 320 px on ${path}`).toEqual([]);
	}
}

test('Standard mode: contrast, reflow, keyboard and targets on every screen', async ({ browser }) => {
	const alex = await memberPage(browser, 'alex');
	await checkScreens(alex.page, [...ADULT_SCREENS, ...ADMIN_SCREENS], 44);
	await alex.context.close();
});

test('Senior mode: the same, with 60 px targets', async ({ browser }) => {
	const june = await memberPage(browser, 'june');
	await expect(june.page.locator('html')).toHaveAttribute('data-mode', 'senior');
	await checkScreens(june.page, ADULT_SCREENS, 60);
	await june.context.close();
});

test("the browser's text size reaches the page and plugin screens, without double scaling", async ({ browser }) => {
	for (const [key, scale] of [
		['alex', 1],
		['june', 1.35]
	] as const) {
		const who = await memberPage(browser, key);
		const page = who.page;
		const sizes = async () =>
			page.evaluate(() => ({
				root: parseFloat(getComputedStyle(document.documentElement).fontSize),
				view: parseFloat(getComputedStyle(document.querySelector('.fa-view-text')!).fontSize)
			}));
		await open(page, '/p/home-maintenance/home');
		const before = await sizes();
		expect(before.root).toBeCloseTo(16 * scale, 0);
		// The plugin screen's own mode is the page's: its text is the page's size, not scaled twice.
		expect(before.view).toBeCloseTo(16 * scale, 0);

		// The reader sets the browser's text size to 200%.
		const cdp = await page.context().newCDPSession(page);
		await cdp.send('Page.setFontSizes', { fontSizes: { standard: 32 } });
		await page.setViewportSize({ width: 360, height: 800 });
		for (const path of ['/p/home-maintenance/home', '/', '/tasks', '/settings']) {
			await open(page, path);
			if (path.startsWith('/p/')) {
				const after = await sizes();
				expect(after.root).toBeCloseTo(32 * scale, 0);
				expect(after.view).toBeCloseTo(32 * scale, 0);
			}
			expect.soft(await sideways(page), `sideways scroll with 200% text on ${path} (${key})`).toEqual([]);
		}
		await who.context.close();
	}
});

test('forced colours (Windows high contrast): the current page and the focus stay visible', async ({ browser }) => {
	const alex = await memberPage(browser, 'alex');
	const page = alex.page;
	await page.emulateMedia({ forcedColors: 'active' });
	await open(page, '/tasks');
	const current = page.getByRole('navigation', { name: 'Main' }).locator('a[aria-current="page"]');
	await expect(current).toHaveCount(1);
	const mark = await current.evaluate((el) => {
		const s = getComputedStyle(el);
		return { outline: s.outlineStyle, width: parseFloat(s.outlineWidth) };
	});
	expect(mark.outline).not.toBe('none');
	expect(mark.width).toBeGreaterThanOrEqual(2);
	const walk = await tabWalk(page);
	expect(walk.stops).toBeGreaterThan(0);
	expect(walk.unseen).toEqual([]);
	await alex.context.close();
});

test('Kid mode: contrast, keyboard and targets on the home screen', async ({ browser }) => {
	const kid = await childOnTablet(browser);
	await expect(kid.page.locator('html')).toHaveAttribute('data-mode', 'kid');
	await checkScreens(kid.page, ['/', '/tasks'], 48);
	await kid.context.close();
});
