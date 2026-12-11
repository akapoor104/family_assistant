// The synthetic family every scenario starts from. Names and addresses are
// made up (example-style `.test` domain); nothing here is copied from real life.

import { readFileSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { Client } from './client.ts';

const PLUGINS_SRC = resolve(dirname(fileURLToPath(import.meta.url)), '../../../plugins');

/** A plugin's version, from its manifest in the checkout. */
export function pluginVersion(id: string): string {
	const manifest = readFileSync(join(PLUGINS_SRC, id, 'manifest.toml'), 'utf8');
	const m = /^version\s*=\s*"([^"]+)"/m.exec(manifest);
	if (!m) throw new Error(`no version in plugins/${id}/manifest.toml`);
	return m[1];
}

export const PLUGINS = [
	'home-maintenance',
	'car-care',
	'health-coach',
	'career-skill-coach',
	'event-planner',
	'shopper',
	'retirement-tax-planner'
] as const;

/** Installed and approved, but never made available: the family has no car. */
export const NOT_AVAILABLE = ['car-care'] as const;

export const PEOPLE = {
	alex: { name: 'Alex Rivera', email: 'alex.rivera@family.test', role: 'admin' },
	sam: { name: 'Sam Rivera', email: 'sam.rivera@family.test', role: 'adult' },
	robin: { name: 'Robin Rivera', role: 'child', birth_year: 2016, pin: '2468' },
	june: { name: 'June Hart', email: 'june.hart@family.test', role: 'adult', mode: 'senior' },
	walt: { name: 'Walt Hart', email: 'walt.hart@family.test', role: 'adult' }
} as const;

export type PersonKey = keyof typeof PEOPLE;

export interface Family {
	/** Member ids by key. */
	ids: Record<PersonKey, string>;
	/** Household ids. */
	households: { rivera: string; hart: string };
	pins: { robin: string };
}

export async function seedFamily(): Promise<Family> {
	const alex = await new Client().signIn(PEOPLE.alex.email);

	// Every plugin that is installed is approved; availability follows below.
	for (const id of PLUGINS) {
		await alex.ok('POST', `/api/admin/plugins/${id}/versions/${pluginVersion(id)}/approve`, {});
	}

	const ids = { alex: alex.me.id as string } as Record<PersonKey, string>;
	const invite = async (key: 'sam' | 'june' | 'walt') => {
		const p = PEOPLE[key];
		const m = await alex.ok('POST', '/api/members', { name: p.name, role: p.role, email: p.email });
		ids[key] = m.id;
	};
	await invite('sam');
	await invite('june');
	await invite('walt');
	const robin = await alex.ok('POST', '/api/members', {
		name: PEOPLE.robin.name,
		role: 'child',
		birth_year: PEOPLE.robin.birth_year,
		guardians: [ids.alex, ids.sam]
	});
	ids.robin = robin.id;
	await alex.ok('POST', `/api/members/${ids.robin}/pin`, { pin: PEOPLE.robin.pin });
	// June chooses Senior mode for herself.
	const june = await new Client().signIn(PEOPLE.june.email);
	await june.ok('POST', `/api/members/${ids.june}/mode`, { mode: 'senior' });

	const rivera = await alex.ok('POST', '/api/households', { name: 'Rivera home' });
	const hart = await alex.ok('POST', '/api/households', { name: 'Hart home' });
	for (const key of ['alex', 'sam', 'robin'] as const) {
		await alex.ok('POST', `/api/households/${rivera.id}/members`, { member_id: ids[key] });
	}
	for (const key of ['june', 'walt'] as const) {
		await alex.ok('POST', `/api/households/${hart.id}/members`, { member_id: ids[key] });
	}

	for (const id of PLUGINS) {
		if ((NOT_AVAILABLE as readonly string[]).includes(id)) continue;
		await alex.ok('PUT', `/api/admin/availability/${id}`, { available: true });
	}

	// Home maintenance is on for each household; the child's practice plugin is on
	// for the child (a guardian turns it on).
	await alex.ok('PUT', '/api/enablement/home-maintenance', { subject: rivera.id, on: true });
	await june.ok('PUT', '/api/enablement/home-maintenance', { subject: hart.id, on: true });
	await alex.ok('PUT', '/api/enablement/career-skill-coach', { subject: ids.robin, on: true });

	return { ids, households: { rivera: rivera.id, hart: hart.id }, pins: { robin: PEOPLE.robin.pin } };
}
