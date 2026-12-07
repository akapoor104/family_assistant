// Shapes of the sharing, family and audit routes (schemas/api.openapi.yaml,
// added by WP-2.3) and the plain words the WP-2.7 screens use for them.

import type { Card } from '#lib/components/SummaryCard.svelte';
import { wording } from './people.ts';

export type Level = 'private' | 'summary' | 'full';
export type SetLevel = Level | 'default';

export interface Grant {
	audience: string;
	level: Level;
	set_by?: string | null;
	set_at: string;
}

export interface Person {
	id: string;
	name: string;
	level: Level;
	why: 'owner' | 'household_adult' | 'guardian' | 'delegate' | 'grant' | 'default' | 'off';
	status_words_only: boolean;
}

export interface SharingEntry {
	id: string;
	name: string;
	family: string;
	kind: 'money' | 'health' | 'general';
	on: boolean;
	grants: Grant[];
	people: Person[];
}

export interface SharingSubject {
	id: string;
	kind: 'member' | 'household';
	name: string;
	relation: 'self' | 'child' | 'household';
	plugins: SharingEntry[];
}

export interface Audience {
	audience: string;
	name: string;
	kind: 'member' | 'household' | 'group';
}

export interface SharingResponse {
	subjects: SharingSubject[];
	audiences: Audience[];
}

export interface FamilyCard {
	subject: string;
	subject_kind: 'member' | 'household';
	subject_name: string;
	plugin: string;
	plugin_name: string;
	family: string;
	level: 'summary' | 'full';
	summary: Card;
}

export interface AuditEntry {
	id: number;
	at: string;
	actor: { id: string; name: string } | null;
	action: string;
	via?: string | null;
	plugin?: string | null;
	detail: string;
}

export interface AuditPage {
	subject: string;
	next_before?: number | null;
	entries: AuditEntry[];
}

export const LEVELS: SetLevel[] = ['private', 'summary', 'full', 'default'];

export function levelName(level: SetLevel): string {
	switch (level) {
		case 'private':
			return 'Private';
		case 'summary':
			return 'Summary';
		case 'full':
			return 'Full';
		default:
			return 'Default';
	}
}

/** What a level means, in plain words (DESIGN_SPEC section 5). */
export function levelMeaning(level: SetLevel): string {
	switch (level) {
		case 'private':
			return wording(
				'They see nothing, not even that this is in use.',
				'They see nothing at all.'
			);
		case 'summary':
			return wording(
				'They see a short status and a few headline numbers.',
				'They see a short note, not the details.'
			);
		case 'full':
			return wording('They see everything in it.', 'They see everything.');
		default:
			return wording(
				'The usual setting for this kind of information applies.',
				'Use the normal setting.'
			);
	}
}

export function kindName(kind: SharingEntry['kind']): string {
	switch (kind) {
		case 'money':
			return 'Money';
		case 'health':
			return 'Health';
		default:
			return 'General';
	}
}

export function whyWords(why: Person['why']): string {
	switch (why) {
		case 'owner':
			return 'their own';
		case 'household_adult':
			return 'adult of the household';
		case 'guardian':
			return 'parent (always)';
		case 'delegate':
			return 'helper';
		case 'grant':
			return 'you chose this';
		case 'default':
			return 'usual setting';
		default:
			return 'turned off';
	}
}

/** The level an audience has been given explicitly, or `default`. */
export function explicitLevel(entry: SharingEntry, audience: string): SetLevel {
	return entry.grants.find((g) => g.audience === audience)?.level ?? 'default';
}

export function actionWords(action: string): string {
	switch (action) {
		case 'view':
			return 'Looked at';
		case 'act':
			return 'Did something in';
		case 'file_open':
			return 'Opened a file in';
		case 'file_upload':
			return 'Added a file to';
		case 'file_delete':
			return 'Removed a file from';
		case 'delegate_granted':
			return 'Gave a helper access to';
		case 'delegate_withdrawn':
			return 'Stopped a helper in';
		case 'sharing_changed':
			return 'Changed sharing for';
		default:
			return 'Used';
	}
}

export function viaWords(via: string | null | undefined): string {
	switch (via) {
		case 'guardian':
			return 'as a parent';
		case 'delegate':
			return 'as a helper';
		case 'grant':
			return 'because it was shared';
		case 'default':
			return 'under the usual setting';
		case 'owner':
			return 'on their own';
		default:
			return '';
	}
}

export function when(iso: string): string {
	const d = new Date(iso);
	return Number.isNaN(d.getTime())
		? iso
		: d.toLocaleString(undefined, { dateStyle: 'medium', timeStyle: 'short' });
}
