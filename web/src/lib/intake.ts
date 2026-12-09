// The intake box's API (`POST /api/intake`, WP-4.5; ARCHITECTURE 5.4).
import { postJson } from './api.ts';
import type { Component } from './view/types.ts';

export interface Followup {
	plugin: string;
	answer: string;
	/** Which answer this is, 1 or 2 (the server's `round` from the question). */
	round: number;
}

export interface TaskOffer {
	title: string;
	data_class: 'public' | 'personal' | 'sensitive';
	/** Set for sensitive text: the only title that leaves the server. */
	public_title?: string;
	/** A day the words named plainly (`2027-01-14`), shown before saving. */
	due?: string;
}

export type IntakeResult =
	| { kind: 'confirm'; plugin: string; subject: string | null; card: Component }
	| { kind: 'ask'; plugin: string; subject: string | null; ask: string; options: string[]; round: number }
	| { kind: 'task'; task: TaskOffer };

/** Sends the text (the original, always) and, for a follow-up, the answer. */
export const sendIntake = (text: string, followup?: Followup) =>
	postJson<IntakeResult>('/api/intake', followup ? { text, followup } : { text });
