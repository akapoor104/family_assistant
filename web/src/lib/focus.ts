/**
 * Keyboard behaviour of a modal dialog (WCAG 2.1.2, 2.4.3): focus moves into it
 * when it opens, Tab and Shift+Tab stay inside it, Escape closes it, and focus
 * goes back to the control that opened it.
 */
const FOCUSABLE =
	'a[href], button:not([disabled]), input:not([disabled]), select:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex="-1"])';

export function dialog(node: HTMLElement, options: { onclose: () => void }) {
	const opener = document.activeElement instanceof HTMLElement ? document.activeElement : null;
	let current = options;

	const inside = () => [...node.querySelectorAll<HTMLElement>(FOCUSABLE)];
	(inside()[0] ?? node).focus();

	function onkeydown(event: KeyboardEvent) {
		if (event.key === 'Escape') {
			event.preventDefault();
			current.onclose();
			return;
		}
		if (event.key !== 'Tab') return;
		const items = inside();
		if (items.length === 0) {
			event.preventDefault();
			return;
		}
		const first = items[0];
		const last = items[items.length - 1];
		const active = document.activeElement;
		if (event.shiftKey && (active === first || !node.contains(active))) {
			event.preventDefault();
			last.focus();
		} else if (!event.shiftKey && (active === last || !node.contains(active))) {
			event.preventDefault();
			first.focus();
		}
	}

	node.addEventListener('keydown', onkeydown);
	return {
		update(next: { onclose: () => void }) {
			current = next;
		},
		destroy() {
			node.removeEventListener('keydown', onkeydown);
			if (opener?.isConnected) opener.focus();
		}
	};
}
