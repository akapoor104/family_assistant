// Shapes of the people routes (schemas/api.openapi.yaml: members, households,
// devices, delegates) and the wording helper the Settings screens share.

import { mode } from './mode.svelte.ts';

export type Role = 'admin' | 'adult' | 'child';

/** Who a member is in the family, when an admin has said (DECISIONS 952). */
export type Generation = 'parent' | 'grandparent' | 'child' | 'other';

export interface PinInfo {
	allowed: boolean;
	set: boolean;
	locked: boolean;
}

export interface Member {
	id: string;
	name: string;
	role: Role;
	mode: string;
	birth_year: number | null;
	/** `null` until an admin sets it; then it decides the parents and grandparents audiences. */
	generation?: Generation | null;
	/** Only admins see emails. */
	email?: string | null;
	guardians: string[];
	households: string[];
	pin: PinInfo;
}

export interface Household {
	id: string;
	name: string;
	members: { id: string; name: string; role: Role }[];
}

export interface Device {
	id: string;
	name: string;
	kind: 'personal' | 'shared';
	member_id: string | null;
	created_at: string;
	last_seen_at: string;
	revoked_at: string | null;
	current: boolean;
}

export interface Delegation {
	id: string;
	plugin: string;
	delegate?: { id: string; name: string };
	owner?: { id: string; name: string };
	created_at: string;
}

export const GENERATION_LABELS: Record<Generation, string> = {
	parent: 'Parent',
	grandparent: 'Grandparent',
	child: 'Child',
	other: 'Other'
};

/** The generations that fit a role: `child` for a child profile, the others for adults. */
export const generationsFor = (role: Role): Generation[] =>
	role === 'child' ? ['child'] : ['parent', 'grandparent', 'other'];

export const ROLE_LABELS: Record<Role, string> = {
	admin: 'Admin',
	adult: 'Adult',
	child: 'Child'
};

/**
 * Picks between full and simple wording from the mode's `wording` token
 * (Kid and Senior say less and more plainly). Screens never look at the
 * mode's name.
 */
export function wording(full: string, simple: string): string {
	return mode.tokens.wording === 'simple' ? simple : full;
}
