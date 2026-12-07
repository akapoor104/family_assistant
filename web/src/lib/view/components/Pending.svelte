<script lang="ts">
	import { viewContext, words } from '../context.ts';
	import type { Component } from '../types.ts';

	let { component: c }: { component: Component } = $props();
	const ctx = viewContext();
</script>

<div class="pending" data-component="pending" role="status">
	<span class="spinner" aria-hidden="true"></span>
	<span>{words(c, typeof c.text === 'string' ? c.text : 'Working on it…', ctx)}</span>
</div>

<style>
	.pending {
		display: flex;
		align-items: center;
		gap: var(--fa-space);
		color: var(--fa-muted);
	}
	.spinner {
		width: 1em;
		height: 1em;
		border: 0.15em solid var(--fa-border);
		border-top-color: var(--fa-accent);
		border-radius: 50%;
		animation: spin 1s linear infinite;
	}
	@keyframes spin {
		to {
			transform: rotate(360deg);
		}
	}
</style>
