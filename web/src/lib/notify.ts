// Shapes of the notification routes (schemas/api.openapi.yaml, /api/notifications/*).

export type Severity = 'info' | 'action_needed' | 'urgent';
export type Channel = 'email' | 'push';

export interface InboxItem {
	id: string;
	severity: Severity;
	title: string;
	body: string;
	data_class: 'public' | 'personal' | 'sensitive';
	source: string;
	link?: { plugin?: string; view?: string; params?: Record<string, unknown>; app?: string } | null;
	read: boolean;
	archived: boolean;
	created_at: string;
}

export interface InboxPage {
	items: InboxItem[];
	next_cursor?: string | null;
}

export interface NotifyPrefs {
	channels: Record<Severity, Channel[]>;
	quiet_hours: { enabled: boolean; start: string; end: string; urgent_breaks_through: boolean };
	digest: { enabled: boolean; time: string };
}

export interface PrefsResponse {
	preferences: NotifyPrefs;
	channels: { email: boolean; push: boolean };
	has_email_address: boolean;
}

export interface PushInfo {
	public_key: string | null;
	devices: { id: string; label: string; created_at: string }[];
}

export const SEVERITIES: { id: Severity; label: string; simple: string }[] = [
	{ id: 'info', label: 'Nice to know', simple: 'Small news' },
	{ id: 'action_needed', label: 'Needs action', simple: 'Needs you' },
	{ id: 'urgent', label: 'Urgent', simple: 'Urgent' }
];

/** Short words for a severity, shown beside an inbox item (never colour alone). */
export function severityLabel(s: Severity): string {
	return s === 'urgent' ? 'Urgent' : s === 'action_needed' ? 'Needs action' : 'Info';
}

/** base64url to the bytes `pushManager.subscribe` wants. */
export function keyBytes(b64url: string): Uint8Array<ArrayBuffer> {
	const pad = '='.repeat((4 - (b64url.length % 4)) % 4);
	const raw = atob((b64url + pad).replace(/-/g, '+').replace(/_/g, '/'));
	const out = new Uint8Array(new ArrayBuffer(raw.length));
	for (let i = 0; i < raw.length; i++) out[i] = raw.charCodeAt(i);
	return out;
}

/** Where an item's link leads inside the app, or null. */
export function linkHref(item: InboxItem): string | null {
	const l = item.link;
	if (!l) return null;
	// A core screen, by its path in the app (review-ready notices, admin alerts).
	if (l.app) return l.app.startsWith('/') && !l.app.startsWith('//') ? l.app : null;
	if (!l.plugin) return null;
	return `/p/${encodeURIComponent(l.plugin)}`;
}
