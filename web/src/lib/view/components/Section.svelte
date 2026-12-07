<script lang="ts">
	import Node from '../Node.svelte';
	import { viewContext, words } from '../context.ts';
	import type { Component } from '../types.ts';

	let { component: c }: { component: Component } = $props();
	const ctx = viewContext();
	const children = $derived((c.children as Component[] | undefined) ?? []);
</script>

<section data-component="section">
	<h2>{words(c, String(c.title), ctx)}</h2>
	<div class="stack">
		{#each children as child, i (i)}
			<Node component={child} />
		{/each}
	</div>
</section>

<style>
	h2 {
		margin: 0 0 var(--fa-space);
		font-size: 1.25em;
	}
	.stack {
		display: flex;
		flex-direction: column;
		gap: calc(var(--fa-space) * 1.5);
	}
</style>
