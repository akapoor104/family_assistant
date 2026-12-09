// Shapes of the feedback routes (WP-6.7; crates/fa-server/src/feedback.rs).

/** `schemas/feedback.schema.json`. */
export interface FeedbackItem {
	id: string;
	plugin: string;
	view: string;
	subject: string;
	from: string;
	kind: 'comment' | 'cheer';
	text?: string;
	at: string;
}

/** `GET /api/plugins/{plugin}/view/{view}/feedback`. */
export interface FeedbackList {
	/** False for the owner of the screen: they read, they do not leave. */
	can_leave: boolean;
	owner: boolean;
	items: FeedbackItem[];
	/** Display names of the members in `items`. */
	names: Record<string, string>;
}

export const MAX_COMMENT = 1000;
