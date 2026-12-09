// Shared test helpers: the seeded family, the fakes' records, the fake clock,
// and signing in through the browser.

import { test as base, expect, type Browser, type BrowserContext, type Page } from '@playwright/test';
import { readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { Client } from './harness/client.ts';
import type { Behaviour, Call } from './harness/fakes.ts';
import { CLOCK_URL, FAKES_URL, SERVER_URL, TIMEZONE } from './harness/ports.ts';
import { PEOPLE, type Family, type PersonKey } from './harness/seed.ts';

export { expect, PEOPLE };
export type { PersonKey };

const RUN_DIR = join(dirname(fileURLToPath(import.meta.url)), '.run');

let loaded: Family | undefined;
/** The seeded family's ids, read when first used (the stack writes them once seeded). */
export const family: Family = new Proxy({} as Family, {
	get: (_t, key) => (loaded ??= JSON.parse(readFileSync(join(RUN_DIR, 'family.json'), 'utf8')))[key as keyof Family]
});
/** Where the server keeps installed plugins (an admin "drops a version" here). */
export const PLUGINS_DIR = join(RUN_DIR, 'data', 'plugins');

export const fakes = {
	async calls(target?: string): Promise<Call[]> {
		const r = await fetch(`${FAKES_URL}/__control/calls${target ? `?target=${target}` : ''}`);
		return (await r.json()) as Call[];
	},
	/** Forgets what was received and puts every behaviour back to its default. */
	async reset(): Promise<void> {
		await fetch(`${FAKES_URL}/__control/reset`, { method: 'POST' });
	},
	async set(b: Partial<Behaviour>): Promise<void> {
		await fetch(`${FAKES_URL}/__control/set`, { method: 'POST', body: JSON.stringify(b) });
	}
};

export const clock = {
	async now(): Promise<Date> {
		const r = await fetch(`${CLOCK_URL}/now`);
		return new Date(((await r.json()) as { now: string }).now);
	},
	/** Moves the fake clock on, running the bus, reminders and Google sync as time passes. */
	async advance(minutes: number): Promise<void> {
		await fetch(`${CLOCK_URL}/advance?minutes=${minutes}`, { method: 'POST' });
	},
	/** Moves the clock on to the next `hour:minute` in the family's time zone. */
	async advanceToLocal(hour: number, minute: number, timeZone = TIMEZONE): Promise<void> {
		const now = await clock.now();
		const parts = new Intl.DateTimeFormat('en-GB', { timeZone, hour: '2-digit', minute: '2-digit', hour12: false })
			.formatToParts(now);
		const h = Number(parts.find((p) => p.type === 'hour')!.value) % 24;
		const m = Number(parts.find((p) => p.type === 'minute')!.value);
		let minutes = (hour * 60 + minute) - (h * 60 + m);
		if (minutes <= 0) minutes += 24 * 60;
		await clock.advance(minutes);
	},
	/** One pass of the workers at the current time. */
	async tick(): Promise<void> {
		await fetch(`${CLOCK_URL}/tick`, { method: 'POST' });
	}
};

/** A signed-in API client for setting a scenario up or checking the server. */
export async function apiAs(key: PersonKey): Promise<Client> {
	const p = PEOPLE[key];
	if (!('email' in p)) throw new Error(`${key} signs in with a PIN`);
	return new Client().signIn(p.email);
}

let contexts = 0;
/** A fresh browser context named to the server's login rate limiter. */
export async function newContext(browser: Browser): Promise<BrowserContext> {
	return browser.newContext({
		baseURL: SERVER_URL,
		extraHTTPHeaders: { 'x-e2e-client': `pw-${process.pid}-${++contexts}` }
	});
}

/** Signs in through the browser: the app's Google link, then the fake provider's account list. */
export async function signInWithGoogle(page: Page, key: PersonKey): Promise<void> {
	const p = PEOPLE[key];
	if (!('email' in p)) throw new Error(`${key} signs in with a PIN`);
	await page.goto('/');
	await page.getByRole('link', { name: 'Sign in with Google' }).click();
	await page.getByRole('link', { name: new RegExp(p.email.replace('.', '\\.')) }).click();
	await expect(page).toHaveURL(/127\.0\.0\.1:\d+\/(\?.*)?$/);
	await expect(page.getByRole('heading', { name: 'Home' })).toBeVisible();
}

/** A new page for `key`, signed in with Google. */
export async function memberPage(browser: Browser, key: PersonKey): Promise<{ page: Page; context: BrowserContext }> {
	const context = await newContext(browser);
	const page = await context.newPage();
	await signInWithGoogle(page, key);
	return { page, context };
}

/** Calls the API from inside a browser context (cookies and CSRF token as the page has them). */
export async function pageApi(page: Page, method: string, path: string, body?: unknown) {
	const me = await page.request.get('/api/me');
	const csrf = ((await me.json()) as { csrf_token: string }).csrf_token;
	const res = await page.request.fetch(path, {
		method,
		headers: { origin: SERVER_URL, 'x-csrf-token': csrf },
		data: body
	});
	let json: any = null;
	try {
		json = await res.json();
	} catch {
		/* no body */
	}
	return { status: res.status(), body: json };
}

export const test = base;
