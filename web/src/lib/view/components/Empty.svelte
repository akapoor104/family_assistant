<script lang="ts">
	import Node from '../Node.svelte';
	import { viewContext, words } from '../context.ts';
	import type { Component } from '../types.ts';

	let { component: c }: { component: Component } = $props();
	const ctx = viewContext();
</script>

<div class="empty" data-component="empty">
	<p class="title">{c.title}</p>
	{#if c.text}<p class="fa-muted">{words(c, String(c.text), ctx)}</p>{/if}
	{#if c.button}<Node component={c.button as Component} />{/if}
</div>

<style>
	.empty {
		text-align: center;
		padding: calc(var(--fa-space) * 3) var(--fa-space);
		border: 1px dashed var(--fa-border);
		border-radius: var(--fa-radius);
		display: flex;
		flex-direction: column;
		align-items: center;
		gap: var(--fa-space);
	}
	p {
		margin: 0;
	}
	.title {
		font-weight: 600;
		font-size: 1.1em;
	}
</style>
