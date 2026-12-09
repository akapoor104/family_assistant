// axe-core helper for component tests. jsdom has no layout, so colour contrast
// is switched off here and checked from the tokens instead (contrast.test.ts).
import axe from 'axe-core';

export const WCAG_TAGS = ['wcag2a', 'wcag2aa', 'wcag21a', 'wcag21aa'];

export async function violations(container: Element): Promise<string[]> {
	const result = await axe.run(container, {
		runOnly: { type: 'tag', values: WCAG_TAGS },
		rules: { 'color-contrast': { enabled: false } }
	});
	return result.violations.map(
		(v) =>
			`${v.id} (${v.impact}): ${v.help}\n` +
			v.nodes.map((n) => `  ${n.html.slice(0, 160)}`).join('\n')
	);
}
