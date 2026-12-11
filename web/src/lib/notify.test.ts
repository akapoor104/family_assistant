import { describe, expect, it } from 'vitest';
import { linkHref, type InboxItem } from './notify.ts';

const item = (link: InboxItem['link']): InboxItem => ({ link }) as InboxItem;

describe('linkHref', () => {
	it('opens a core screen by its path', () => {
		expect(linkHref(item({ app: '/settings/system' }))).toBe('/settings/system');
		expect(linkHref(item({ app: '/reviews' }))).toBe('/reviews');
	});

	it('never leaves the app', () => {
		expect(linkHref(item({ app: '//evil.example/x' }))).toBeNull();
		expect(linkHref(item({ app: 'https://evil.example' }))).toBeNull();
	});

	it('opens a plugin screen, and nothing without a link', () => {
		expect(linkHref(item({ plugin: 'car-care', view: 'home' }))).toBe('/p/car-care');
		expect(linkHref(item(null))).toBeNull();
		expect(linkHref(item({}))).toBeNull();
	});
});
