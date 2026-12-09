// Shapes of the family feed routes (WP-6.6; crates/fa-server/src/feed.rs) and
// the plain words the Feed screen uses for them.

export type FeedKind = 'milestone' | 'note' | 'ask_to_see';
export type AskState = 'pending' | 'approved' | 'declined';

/** `schemas/feed-item.schema.json`. */
export interface FeedItem {
	id: string;
	kind: FeedKind | 'suggestion';
	from: string;
	to: string;
	plugin?: string;
	text: string;
	level?: 'summary' | 'full';
	state?: AskState;
	reactions?: { by: string; kind: 'cheer' }[];
	at: string;
}

/** One item with what the screen needs beside it. */
export interface FeedEntry {
	item: FeedItem;
	from_name: string;
	to_name: string;
	plugin_name: string | null;
	cheered_by_me: boolean;
	can_decide: boolean;
}

export interface FeedPage {
	entries: FeedEntry[];
	next_before: number | null;
}

export interface Named {
	id: string;
	name: string;
}

export interface FeedPeople {
	members: Named[];
	households: Named[];
}

export interface DiscoveryPlugin {
	id: string;
	name: string;
	family: string;
	description: string;
	/** The viewer has it on. */
	on: boolean;
	/** The viewer lets the family see that they use it. */
	discoverable: boolean;
	/** Others who let the family see that they use it. */
	users: Named[];
}

export const FAMILY = 'family';

/** The line for an item, in the words of its kind. */
export function headline(e: FeedEntry): string {
	const { item } = e;
	if (item.kind === 'milestone') return `${e.from_name}: ${item.text}`;
	if (item.kind === 'ask_to_see') {
		const what = e.plugin_name ?? item.plugin ?? 'a plugin';
		const level = item.level === 'full' ? 'everything' : 'a summary';
		return `${e.from_name} asked ${e.to_name} to see ${level} of ${what}`;
	}
	const to = item.to === FAMILY ? 'the family' : e.to_name;
	return `${e.from_name} to ${to}`;
}

export function stateWords(state: AskState | undefined): string {
	if (state === 'approved') return 'Approved';
	if (state === 'declined') return 'Declined';
	return 'Waiting for an answer';
}

/** A short local date and time. */
export function when(at: string): string {
	const d = new Date(at);
	return Number.isNaN(d.getTime())
		? ''
		: d.toLocaleString(undefined, { dateStyle: 'medium', timeStyle: 'short' });
}
