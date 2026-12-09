<script lang="ts">
	import Node from '../Node.svelte';
	import { STATUS_LABEL, nextHeading, viewContext, words } from '../context.ts';
	import type { Component } from '../types.ts';

	let { component: c }: { component: Component } = $props();
	const ctx = viewContext();
	const level = nextHeading();
	const children = $derived((c.children as Component[] | undefined) ?? []);
	const status = $derived(typeof c.status === 'string' ? c.status : 'none');
</script>

<div class="card fa-status-{status}" data-component="card" data-status={status}>
	{#if c.title || STATUS_LABEL[status]}
		<div class="head">
			{#if c.title}<svelte:element this={`h${level}`} class="title">{words(c, String(c.title), ctx)}</svelte:element>{/if}
			{#if STATUS_LABEL[status]}<span class="fa-badge">{STATUS_LABEL[status]}</span>{/if}
		</div>
	{/if}
	<div class="stack">
		{#each children as child, i (i)}
			<Node component={child} />
		{/each}
	</div>
</div>

<style>
	.card {
		background: var(--fa-surface);
		border: 1px solid var(--fa-border);
		border-left: calc(var(--fa-space) * 0.5) solid var(--fa-status, var(--fa-border));
		border-radius: var(--fa-radius);
		padding: calc(var(--fa-space) * 2);
	}
	.head {
		display: flex;
		flex-wrap: wrap;
		align-items: center;
		justify-content: space-between;
		gap: var(--fa-space);
		margin-bottom: var(--fa-space);
	}
	.title {
		margin: 0;
		font-size: 1.1em;
	}
	.stack {
		display: flex;
		flex-direction: column;
		gap: calc(var(--fa-space) * 1.5);
	}
</style>
