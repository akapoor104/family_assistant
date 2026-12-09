/**
 * Interface modes as design tokens (ARCHITECTURE section 12, DESIGN_SPEC section 2).
 *
 * Every difference between modes lives here. Components read CSS variables
 * (set by `applyMode`) or the non-visual tokens below; they never branch on the
 * mode name directly.
 */

export const MODES = ['standard', 'kid', 'senior', 'hub'] as const;
export type Mode = (typeof MODES)[number];

export const DEFAULT_MODE: Mode = 'standard';

export interface Palette {
	bg: string;
	surface: string;
	text: string;
	muted: string;
	accent: string;
	onAccent: string;
	/** Borders of controls; must reach 3:1 against surface (WCAG 1.4.11). */
	border: string;
	/** Status colours (cards, list items, stats); also used for text, so 4.5:1. */
	ok: string;
	attention: string;
	urgent: string;
}

export interface ModeTokens {
	label: string;
	/** Multiplier on the base text size (16px). Senior must be at least 1.3. */
	textScale: number;
	/** Multiplier on the base spacing unit (8px). */
	spaceScale: number;
	/** Minimum height and width of anything tappable, in px. */
	touchTarget: number;
	radius: number;
	focusWidth: number;
	palette: Palette;
	/** Most list items or cards shown on one screen before "more". */
	itemsPerScreen: number;
	/** `simple` picks a component's `simple_text` when it has one. */
	wording: 'full' | 'simple';
	/** Hub displays show content but accept no input. */
	readOnly: boolean;
	/** Kid mode shows no money figures. */
	showMoney: boolean;
	/** Senior mode keeps the voice button on every screen. */
	voiceAlwaysVisible: boolean;
	/** List items offer their one main action only; the others sit behind "More" (Senior). */
	oneActionPerItem: boolean;
	/** Words of the intake box; Hub has no input, so no words. */
	intake: { placeholder: string; send: string; ask: string; keep: string; skip: string };
	/** Words of the voice button (WP-4.6); Hub has none. */
	voice: { start: string; stop: string; recording: string; working: string; failed: string };
}

export const TOKENS: Record<Mode, ModeTokens> = {
	standard: {
		label: 'Standard',
		textScale: 1,
		spaceScale: 1,
		touchTarget: 44,
		radius: 8,
		focusWidth: 2,
		palette: {
			bg: '#f7f7f5',
			surface: '#ffffff',
			text: '#1c1c1e',
			muted: '#55555a',
			accent: '#1d5fbf',
			onAccent: '#ffffff',
			border: '#85858b',
			ok: '#1e7a34',
			attention: '#8a5300',
			urgent: '#b3261e'
		},
		itemsPerScreen: 20,
		wording: 'full',
		readOnly: false,
		showMoney: true,
		voiceAlwaysVisible: false,
		oneActionPerItem: false,
		intake: {
			placeholder: 'Add something, like: rotate the tires in March',
			send: 'Send',
			ask: 'A question first',
			keep: 'Save as a task',
			skip: 'Cancel'
		},
		voice: {
			start: 'Speak',
			stop: 'Stop',
			recording: 'Listening. Press Stop when you are done.',
			working: 'Working out what you said...',
			failed: 'Voice is not working right now. You can type instead.'
		}
	},
	kid: {
		label: 'Kid',
		textScale: 1.125,
		spaceScale: 1.25,
		touchTarget: 48,
		radius: 16,
		focusWidth: 3,
		palette: {
			bg: '#fff8ec',
			surface: '#ffffff',
			text: '#1f2430',
			muted: '#4a5060',
			accent: '#6b3fc4',
			onAccent: '#ffffff',
			border: '#857e93',
			ok: '#1e7a34',
			attention: '#8a5300',
			urgent: '#b3261e'
		},
		itemsPerScreen: 5,
		wording: 'simple',
		readOnly: false,
		showMoney: false,
		voiceAlwaysVisible: false,
		oneActionPerItem: false,
		intake: {
			placeholder: 'Tell me what to remember',
			send: 'Go',
			ask: 'Quick question',
			keep: 'Yes, save it',
			skip: 'Never mind'
		},
		voice: {
			start: 'Talk',
			stop: 'Done',
			recording: 'I am listening. Press Done when you finish.',
			working: 'Thinking about what you said...',
			failed: 'Talking is not working now. You can type instead.'
		}
	},
	senior: {
		label: 'Senior',
		textScale: 1.35,
		spaceScale: 1.5,
		touchTarget: 60,
		radius: 8,
		focusWidth: 4,
		palette: {
			bg: '#ffffff',
			surface: '#ffffff',
			text: '#000000',
			muted: '#2b2b2b',
			accent: '#0b3d91',
			onAccent: '#ffffff',
			border: '#000000',
			ok: '#0f4d1f',
			attention: '#5c3400',
			urgent: '#7d1710'
		},
		itemsPerScreen: 3,
		wording: 'simple',
		readOnly: false,
		showMoney: true,
		voiceAlwaysVisible: true,
		oneActionPerItem: true,
		intake: {
			placeholder: 'Type what you need to remember',
			send: 'Send',
			ask: 'One question',
			keep: 'Yes, save it',
			skip: 'No, thank you'
		},
		voice: {
			start: 'Speak',
			stop: 'Stop',
			recording: 'Listening. Press Stop when you have finished speaking.',
			working: 'One moment, please...',
			failed: 'Speaking is not working right now. Please type instead.'
		}
	},
	hub: {
		label: 'Hub',
		textScale: 1.5,
		spaceScale: 1.5,
		touchTarget: 60,
		radius: 12,
		focusWidth: 4,
		palette: {
			bg: '#101418',
			surface: '#1b2128',
			text: '#f4f6f8',
			muted: '#b8c0c8',
			accent: '#7fb2ff',
			onAccent: '#0b1420',
			border: '#6b7682',
			ok: '#5ccf7a',
			attention: '#f0b44c',
			urgent: '#ff8a80'
		},
		itemsPerScreen: 6,
		wording: 'full',
		readOnly: true,
		showMoney: true,
		voiceAlwaysVisible: false,
		oneActionPerItem: false,
		intake: { placeholder: '', send: '', ask: '', keep: '', skip: '' },
		voice: { start: '', stop: '', recording: '', working: '', failed: '' }
	}
};

export function isMode(value: unknown): value is Mode {
	return typeof value === 'string' && (MODES as readonly string[]).includes(value);
}

/** The CSS custom properties for a mode. */
export function cssVars(mode: Mode): Record<string, string> {
	const t = TOKENS[mode];
	const p = t.palette;
	return {
		'--fa-text-base': `${16 * t.textScale}px`,
		'--fa-text-scale': String(t.textScale),
		'--fa-space': `${8 * t.spaceScale}px`,
		'--fa-touch': `${t.touchTarget}px`,
		'--fa-radius': `${t.radius}px`,
		'--fa-focus-width': `${t.focusWidth}px`,
		'--fa-bg': p.bg,
		'--fa-surface': p.surface,
		'--fa-text': p.text,
		'--fa-muted': p.muted,
		'--fa-accent': p.accent,
		'--fa-on-accent': p.onAccent,
		'--fa-border': p.border,
		'--fa-ok': p.ok,
		'--fa-attention': p.attention,
		'--fa-urgent': p.urgent
	};
}

/** Sets `data-mode` and the mode's CSS variables on an element (normally `<html>`). */
export function applyMode(el: HTMLElement, mode: Mode): void {
	el.dataset.mode = mode;
	for (const [name, value] of Object.entries(cssVars(mode))) {
		el.style.setProperty(name, value);
	}
}

/** WCAG 2.1 contrast ratio between two `#rrggbb` colours. */
export function contrastRatio(a: string, b: string): number {
	const la = luminance(a);
	const lb = luminance(b);
	const [hi, lo] = la > lb ? [la, lb] : [lb, la];
	return (hi + 0.05) / (lo + 0.05);
}

function luminance(hex: string): number {
	const m = /^#([0-9a-f]{6})$/i.exec(hex);
	if (!m) throw new Error(`not a #rrggbb colour: ${hex}`);
	const n = parseInt(m[1], 16);
	const channel = (c: number) => {
		const s = c / 255;
		return s <= 0.03928 ? s / 12.92 : ((s + 0.055) / 1.055) ** 2.4;
	};
	return (
		0.2126 * channel((n >> 16) & 0xff) +
		0.7152 * channel((n >> 8) & 0xff) +
		0.0722 * channel(n & 0xff)
	);
}
