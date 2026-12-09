import { getContext, setContext } from 'svelte';
import { TOKENS, type Mode, type ModeTokens } from '#lib/modes.ts';
import type { Base, Field, ViewHandlers } from './types.ts';

const KEY = Symbol('fa-view');

export interface ViewContext {
	mode: Mode;
	tokens: ModeTokens;
	handlers: ViewHandlers;
}

export function setViewContext(ctx: ViewContext): void {
	setContext(KEY, ctx);
}

export function viewContext(): ViewContext {
	const ctx = getContext<ViewContext | undefined>(KEY);
	if (!ctx) throw new Error('view components must be rendered inside <View>');
	return ctx;
}

export function contextFor(mode: Mode, handlers: ViewHandlers): ViewContext {
	return { mode, tokens: TOKENS[mode], handlers };
}

/** Whether a component or field is shown in this mode. */
export function shown(c: Pick<Base, 'hide_in'>, ctx: ViewContext): boolean {
	return !c.hide_in?.includes(ctx.mode);
}

/** Whether a field is shown: `hide_in`, and money fields where money is hidden. */
export function fieldShown(f: Field, ctx: ViewContext): boolean {
	return shown(f, ctx) && (f.kind !== 'money' || ctx.tokens.showMoney);
}

/** `simple_text` in modes that want simple wording, else `full`. */
export function words(c: { simple_text?: string }, full: string, ctx: ViewContext): string {
	return ctx.tokens.wording === 'simple' && c.simple_text ? c.simple_text : full;
}

/** Only https links leave the app (sources, external references). */
export function safeHttpsUrl(url: unknown): string | undefined {
	if (typeof url !== 'string') return undefined;
	try {
		const u = new URL(url);
		return u.protocol === 'https:' ? u.href : undefined;
	} catch {
		return undefined;
	}
}

export const STATUS_LABEL: Record<string, string> = {
	ok: 'OK',
	attention: 'Needs attention',
	urgent: 'Urgent'
};

export function formatNumber(n: unknown): string {
	return typeof n === 'number' ? n.toLocaleString() : String(n ?? '');
}

export function formatSize(bytes: number): string {
	if (bytes < 1024) return `${bytes} B`;
	if (bytes < 1024 * 1024) return `${Math.round(bytes / 1024)} KB`;
	return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

/** A date or timestamp as the member's locale shows it. */
export function formatDate(value: string): string {
	const dateOnly = /^\d{4}-\d{2}-\d{2}$/.test(value);
	const d = new Date(dateOnly ? `${value}T12:00:00` : value);
	if (Number.isNaN(d.getTime())) return value;
	return dateOnly
		? d.toLocaleDateString(undefined, { day: 'numeric', month: 'short', year: 'numeric' })
		: d.toLocaleString(undefined, { day: 'numeric', month: 'short', year: 'numeric', hour: 'numeric', minute: '2-digit' });
}

const HEADING = Symbol('fa-heading');

/**
 * Heading level for a component's own title: one deeper than the nearest
 * enclosing titled component, so levels never skip (Page h1, Section h2, ...).
 * Children of the caller get the next level in turn. Call once, while the
 * component initialises.
 */
export function nextHeading(): number {
	const parent = getContext<number | undefined>(HEADING) ?? 1;
	const level = Math.min(parent + 1, 6);
	setContext(HEADING, level);
	return level;
}

/** The page title is level 1; everything below it starts at 2. */
export function pageHeading(): void {
	setContext(HEADING, 1);
}
