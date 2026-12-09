// Colour contrast (WCAG 1.4.3, 1.4.11) from the mode design tokens. jsdom has
// no layout, so axe cannot check this; the pairs below are the ones the
// components draw (text on page or card, text on filled buttons, status words,
// control borders, focus ring).
import { describe, expect, it } from 'vitest';
import { readFileSync } from 'node:fs';
import { MODES, TOKENS, contrastRatio, cssVars, type Mode } from '#lib/modes.ts';

const TEXT = 4.5;
const UI = 3;

interface Pair {
	what: string;
	fg: string;
	bg: string;
	min: number;
}

function pairs(mode: Mode): Pair[] {
	const p = TOKENS[mode].palette;
	const out: Pair[] = [];
	for (const [bgName, bg] of [
		['page', p.bg],
		['card', p.surface]
	] as const) {
		out.push(
			{ what: `text on ${bgName}`, fg: p.text, bg, min: TEXT },
			{ what: `muted text on ${bgName}`, fg: p.muted, bg, min: TEXT },
			{ what: `links and accent text on ${bgName}`, fg: p.accent, bg, min: TEXT },
			{ what: `ok text on ${bgName}`, fg: p.ok, bg, min: TEXT },
			{ what: `attention text on ${bgName}`, fg: p.attention, bg, min: TEXT },
			{ what: `urgent text on ${bgName}`, fg: p.urgent, bg, min: TEXT },
			{ what: `control border on ${bgName}`, fg: p.border, bg, min: UI },
			{ what: `focus ring on ${bgName}`, fg: p.accent, bg, min: UI },
			{ what: `status stripe (ok) on ${bgName}`, fg: p.ok, bg, min: UI },
			{ what: `status stripe (attention) on ${bgName}`, fg: p.attention, bg, min: UI },
			{ what: `status stripe (urgent) on ${bgName}`, fg: p.urgent, bg, min: UI }
		);
	}
	out.push(
		{ what: 'text on a filled accent button or current nav link', fg: p.onAccent, bg: p.accent, min: TEXT },
		{ what: 'text on the urgent (recording) button', fg: p.onAccent, bg: p.urgent, min: TEXT },
		// Placeholders use the muted colour on the input's card colour.
		{ what: 'placeholder text', fg: p.muted, bg: p.surface, min: TEXT }
	);
	return out;
}

describe.each(MODES)('contrast, %s mode', (mode) => {
	it.each(pairs(mode).map((x) => [x.what, x] as const))('%s', (_what, x) => {
		const ratio = contrastRatio(x.fg, x.bg);
		expect(ratio, `${x.fg} on ${x.bg} is ${ratio.toFixed(2)}:1`).toBeGreaterThanOrEqual(x.min);
	});
});

describe('Senior mode', () => {
	it('has text at 1.3 times Standard or more, in the tokens and in the CSS it sets', () => {
		const ratio = TOKENS.senior.textScale / TOKENS.standard.textScale;
		expect(ratio).toBeGreaterThanOrEqual(1.3);
		const px = (m: Mode) => parseFloat(cssVars(m)['--fa-text-base']);
		expect(px('senior') / px('standard')).toBeGreaterThanOrEqual(1.3);
		expect(Number(cssVars('senior')['--fa-text-scale'])).toBeGreaterThanOrEqual(1.3);
	});

	it('is high contrast: 7:1 for every text colour', () => {
		const p = TOKENS.senior.palette;
		for (const fg of [p.text, p.muted, p.accent, p.ok, p.attention, p.urgent]) {
			expect(contrastRatio(fg, p.bg)).toBeGreaterThanOrEqual(7);
		}
		expect(contrastRatio(p.onAccent, p.accent)).toBeGreaterThanOrEqual(7);
		expect(contrastRatio(p.onAccent, p.urgent)).toBeGreaterThanOrEqual(7);
	});

	it('has touch targets of 44 px or more and a focus ring at least as thick as Standard', () => {
		expect(TOKENS.senior.touchTarget).toBeGreaterThanOrEqual(44);
		expect(TOKENS.senior.focusWidth).toBeGreaterThanOrEqual(TOKENS.standard.focusWidth);
	});
});

describe('every mode', () => {
	it.each(MODES)('%s: touch targets reach 44 px, focus ring at least 2 px', (m) => {
		expect(TOKENS[m].touchTarget).toBeGreaterThanOrEqual(44);
		expect(TOKENS[m].focusWidth).toBeGreaterThanOrEqual(2);
	});
});

/** Every component source, by path under `src/`; `app.css` is imported on its own. */
const appCss = readFileSync(`${process.cwd()}/src/app.css`, 'utf8');
const withCss = (sources: Record<string, string>) => ({ ...sources, '/src/app.css': appCss });
const SOURCES = import.meta.glob<string>('/src/**/*.svelte', {
	query: '?raw',
	import: 'default',
	eager: true
});

describe('colours come from the tokens only', () => {
	it('no component or stylesheet writes its own colour', () => {
		const literal = /#[0-9a-fA-F]{3,8}\b|\brgba?\(|\bhsla?\(/;
		const offenders = Object.entries(withCss(SOURCES))
			.filter(([, text]) => literal.test(text.replace(/<!--[\s\S]*?-->/g, '')))
			.map(([path]) => path);
		expect(Object.keys(SOURCES).length).toBeGreaterThan(50);
		expect(offenders).toEqual([]);
	});

	it('the focus ring is drawn from tokens and never removed', () => {
		const css = appCss;
		expect(css).toMatch(/:focus-visible\s*{[^}]*var\(--fa-focus-width\)[^}]*var\(--fa-accent\)/);
		const offenders = Object.entries(withCss(SOURCES))
			.filter(([, text]) => /outline:\s*(none|0)\b/.test(text))
			.map(([path]) => path);
		// `main:focus` only: the skip link target is not a control.
		expect(offenders).toEqual(['/src/app.css']);
	});
});
