<script lang="ts">
	import Node from '../Node.svelte';
	import { pageHeading, viewContext, words } from '../context.ts';
	import type { Component } from '../types.ts';

	let { component: c }: { component: Component } = $props();
	const ctx = viewContext();
	pageHeading();
	const children = $derived((c.children as Component[] | undefined) ?? []);
</script>

<article class="page" data-component="page">
	<h1>{c.title}</h1>
	{#if c.subtitle}
		<p class="fa-muted subtitle">{words(c, String(c.subtitle), ctx)}</p>
	{/if}
	<div class="stack">
		{#each children as child, i (i)}
			<Node component={child} />
		{/each}
	</div>
</article>

<style>
	h1 {
		margin: 0 0 calc(var(--fa-space) * 0.5);
		font-size: 1.6em;
		line-height: 1.2;
	}
	.subtitle {
		margin: 0 0 calc(var(--fa-space) * 2);
	}
	.stack {
		display: flex;
		flex-direction: column;
		gap: calc(var(--fa-space) * 2);
	}
</style>
