<script lang="ts">
	import { formatNumber, viewContext, words } from '../context.ts';
	import type { Component } from '../types.ts';

	let { component: c }: { component: Component } = $props();
	const ctx = viewContext();
	const max = $derived(Number(c.max) > 0 ? Number(c.max) : 1);
	const value = $derived(Math.min(Math.max(Number(c.value) || 0, 0), max));
	const id = `fa-progress-${Math.random().toString(36).slice(2)}`;
</script>

<div class="progress" data-component="progress">
	<div class="row">
		<span id={id}>{c.label}</span>
		<span class="fa-muted">
			{formatNumber(c.value)} of {formatNumber(c.max)}{#if c.unit} {c.unit}{/if}
		</span>
	</div>
	<progress aria-labelledby={id} {max} {value}></progress>
	{#if c.note}<p class="fa-muted note">{words(c, String(c.note), ctx)}</p>{/if}
</div>

<style>
	.row {
		display: flex;
		justify-content: space-between;
		gap: var(--fa-space);
		flex-wrap: wrap;
	}
	progress {
		width: 100%;
		height: calc(var(--fa-space) * 1.5);
		accent-color: var(--fa-accent);
	}
	.note {
		margin: 0;
	}
</style>
