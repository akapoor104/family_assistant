// The hub page's data (`GET /api/hub`, WP-6.2). Summary level only.

import type { Card } from '#lib/components/SummaryCard.svelte';

export interface HubTask {
	title: string;
	due: string | null;
	severity: string;
	assignee: string;
}

export interface HubCard {
	plugin: string;
	name: string;
	subject: string;
	subject_name: string;
	card: Card;
}

export interface HubPage {
	display: { id: string; name: string };
	household: { id: string; name: string };
	/** The server's clock, ISO 8601 with offset. */
	now: string;
	/** IANA name of the family's time zone. */
	timezone: string;
	tasks: HubTask[];
	cards: HubCard[];
}

/** A display as an admin sees it. */
export interface HubDisplayInfo {
	id: string;
	name: string;
	household: { id: string; name: string | null };
	state: 'waiting' | 'enrolled' | 'expired' | 'revoked';
	created_at: string;
	last_seen_at: string | null;
	revoked_at: string | null;
}

/** How often the page asks again. */
export const REFRESH_MS = 60_000;

/** Time and date text in the family's zone. */
export function clockText(at: Date, timezone: string): { time: string; date: string } {
	return {
		time: at.toLocaleTimeString([], { timeZone: timezone, hour: 'numeric', minute: '2-digit' }),
		date: at.toLocaleDateString([], {
			timeZone: timezone,
			weekday: 'long',
			month: 'long',
			day: 'numeric'
		})
	};
}
