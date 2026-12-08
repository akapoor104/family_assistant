import { afterEach, describe, expect, it, vi } from 'vitest';
import { canRecord, pickMimeType } from './voice.ts';

// Every source file of the web app, as text.
const SOURCES = import.meta.glob('/src/**/*.{ts,svelte,js,css,html}', {
	query: '?raw',
	import: 'default',
	eager: true
}) as Record<string, string>;

describe('voice', () => {
	afterEach(() => vi.unstubAllGlobals());

	// CLAUDE.md rule 6: speech is transcribed on the home server, never by the
	// browser's recognition service (which sends audio to its vendor).
	it('never uses the browser recognition service anywhere in web/src', () => {
		// Built from pieces so this file does not match itself.
		const banned = [['Speech', 'Recognition'].join(''), ['webkit', 'Speech', 'Recognition'].join('')];
		expect(Object.keys(SOURCES).length).toBeGreaterThan(20);
		for (const [file, text] of Object.entries(SOURCES)) {
			for (const name of banned) expect(text.includes(name), `${name} in ${file}`).toBe(false);
		}
	});

	it('picks the first supported type and reports no support without a recorder', () => {
		expect(pickMimeType()).toBeNull();
		expect(canRecord()).toBe(false);
		vi.stubGlobal('MediaRecorder', { isTypeSupported: (t: string) => t === 'audio/mp4' });
		expect(pickMimeType()).toBe('audio/mp4');
		vi.stubGlobal('MediaRecorder', { isTypeSupported: () => true });
		expect(pickMimeType()).toBe('audio/webm;codecs=opus');
		vi.stubGlobal('MediaRecorder', { isTypeSupported: () => false });
		expect(pickMimeType()).toBeNull();
	});
});
