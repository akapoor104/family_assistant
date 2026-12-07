<script lang="ts">
	import { viewContext, words } from '../context.ts';
	import type { Component } from '../types.ts';

	let { component: c }: { component: Component } = $props();
	const ctx = viewContext();
	const KIND: Record<string, string> = {
		info: 'Information',
		tip: 'Tip',
		warning: 'Warning',
		disclaimer: 'Please note'
	};
	const kind = $derived(typeof c.kind === 'string' && KIND[c.kind] ? c.kind : 'info');
</script>

<aside class="callout {kind}" data-component="callout" aria-label={String(c.title ?? KIND[kind])}>
	<strong>{c.title ?? KIND[kind]}</strong>
	<p>{words(c, String(c.text), ctx)}</p>
</aside>

<style>
	.callout {
		border: 1px solid var(--fa-border);
		border-left: calc(var(--fa-space) * 0.5) solid var(--fa-accent);
		border-radius: var(--fa-radius);
		background: var(--fa-surface);
		padding: var(--fa-space) calc(var(--fa-space) * 1.5);
	}
	.warning {
		border-left-color: var(--fa-attention);
	}
	.disclaimer {
		border-left-color: var(--fa-muted);
	}
	p {
		margin: calc(var(--fa-space) * 0.25) 0 0;
	}
</style>
