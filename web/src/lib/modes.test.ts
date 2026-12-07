import { describe, expect, it } from 'vitest';
import { MODES, TOKENS, applyMode, contrastRatio, cssVars, isMode } from './modes.ts';

describe('mode tokens', () => {
	it('defines exactly the four modes from the design spec', () => {
		expect([...MODES]).toEqual(['standard', 'kid', 'senior', 'hub']);
		expect(Object.keys(TOKENS).sort()).toEqual([...MODES].sort());
	});

	it('gives every mode the same set of CSS variables', () => {
		const names = Object.keys(cssVars('standard')).sort();
		for (const m of MODES) expect(Object.keys(cssVars(m)).sort()).toEqual(names);
	});

	it('scales Senior text to at least 1.3x (non-functional target)', () => {
		expect(TOKENS.senior.textScale).toBeGreaterThanOrEqual(1.3);
		expect(cssVars('senior')['--fa-text-base']).toBe(`${16 * TOKENS.senior.textScale}px`);
	});

	it('gives Senior larger touch targets and fewer items than Standard', () => {
		expect(TOKENS.senior.touchTarget).toBeGreaterThan(TOKENS.standard.touchTarget);
		expect(TOKENS.senior.itemsPerScreen).toBeLessThan(TOKENS.standard.itemsPerScreen);
	});

	it('keeps every touch target at 44px or more', () => {
		for (const m of MODES) expect(TOKENS[m].touchTarget).toBeGreaterThanOrEqual(44);
	});

	it('meets WCAG AA contrast in every mode', () => {
		for (const m of MODES) {
			const p = TOKENS[m].palette;
			for (const bg of [p.bg, p.surface]) {
				expect(contrastRatio(p.text, bg), `${m} text`).toBeGreaterThanOrEqual(4.5);
				expect(contrastRatio(p.muted, bg), `${m} muted`).toBeGreaterThanOrEqual(4.5);
				expect(contrastRatio(p.accent, bg), `${m} accent`).toBeGreaterThanOrEqual(4.5);
				expect(contrastRatio(p.border, bg), `${m} border`).toBeGreaterThanOrEqual(3);
				for (const status of ['ok', 'attention', 'urgent'] as const) {
					expect(contrastRatio(p[status], bg), `${m} ${status}`).toBeGreaterThanOrEqual(4.5);
				}
			}
			expect(contrastRatio(p.onAccent, p.accent), `${m} on accent`).toBeGreaterThanOrEqual(4.5);
		}
	});

	it('gives Senior high contrast (AAA, 7:1) for text', () => {
		const p = TOKENS.senior.palette;
		expect(contrastRatio(p.text, p.bg)).toBeGreaterThanOrEqual(7);
		expect(contrastRatio(p.muted, p.bg)).toBeGreaterThanOrEqual(7);
		expect(contrastRatio(p.onAccent, p.accent)).toBeGreaterThanOrEqual(7);
	});

	it('encodes the behavioural differences from the design spec', () => {
		expect(TOKENS.kid.showMoney).toBe(false);
		expect(TOKENS.kid.wording).toBe('simple');
		expect(TOKENS.senior.voiceAlwaysVisible).toBe(true);
		expect(TOKENS.hub.readOnly).toBe(true);
		for (const m of ['standard', 'kid', 'senior'] as const) expect(TOKENS[m].readOnly).toBe(false);
	});
});

describe('applyMode', () => {
	it('sets data-mode and the CSS variables on the element', () => {
		const el = document.createElement('div');
		applyMode(el, 'hub');
		expect(el.dataset.mode).toBe('hub');
		expect(el.style.getPropertyValue('--fa-bg')).toBe(TOKENS.hub.palette.bg);
		applyMode(el, 'senior');
		expect(el.dataset.mode).toBe('senior');
		expect(el.style.getPropertyValue('--fa-touch')).toBe('60px');
	});
});

describe('helpers', () => {
	it('recognises mode names', () => {
		expect(isMode('kid')).toBe(true);
		expect(isMode('admin')).toBe(false);
		expect(isMode(null)).toBe(false);
	});

	it('computes known contrast ratios', () => {
		expect(contrastRatio('#000000', '#ffffff')).toBeCloseTo(21, 5);
		expect(contrastRatio('#ffffff', '#ffffff')).toBeCloseTo(1, 5);
		expect(() => contrastRatio('red', '#ffffff')).toThrow();
	});
});
