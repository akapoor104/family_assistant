<script lang="ts">
	import { STATUS_LABEL, formatDate, viewContext } from '../context.ts';
	import type { Component, Status } from '../types.ts';
	import More from './More.svelte';

	interface Item {
		date: string;
		title: string;
		note?: string;
		status?: Status;
		done?: boolean;
	}

	let { component: c }: { component: Component } = $props();
	const ctx = viewContext();
	const items = $derived((c.items as Item[] | undefined) ?? []);
	let expanded = $state(false);
	const visible = $derived(expanded ? items : items.slice(0, ctx.tokens.itemsPerScreen));
</script>

<div data-component="timeline">
	<ol>
		{#each visible as item, i (i)}
			{@const status = item.status ?? 'none'}
			<li class="fa-status-{status}" class:done={item.done}>
				<time datetime={item.date} class="fa-muted">{formatDate(item.date)}</time>
				<span class="title">
					{#if item.done}<span aria-hidden="true">✓ </span><span class="fa-visually-hidden">Done: </span>{/if}{item.title}
				</span>
				{#if STATUS_LABEL[status]}<span class="fa-badge">{STATUS_LABEL[status]}</span>{/if}
				{#if item.note}<span class="fa-muted note">{item.note}</span>{/if}
			</li>
		{/each}
	</ol>
	<More hidden={items.length - visible.length} onshow={() => (expanded = true)} />
</div>

<style>
	ol {
		list-style: none;
		margin: 0;
		padding: 0 0 0 var(--fa-space);
		border-left: 2px solid var(--fa-border);
	}
	li {
		position: relative;
		display: flex;
		flex-wrap: wrap;
		align-items: baseline;
		gap: var(--fa-space);
		padding: calc(var(--fa-space) * 0.5) 0 calc(var(--fa-space) * 0.5) var(--fa-space);
	}
	li::before {
		content: '';
		position: absolute;
		left: calc(var(--fa-space) * -1 - 6px);
		top: 0.9em;
		width: 10px;
		height: 10px;
		border-radius: 50%;
		background: var(--fa-status, var(--fa-border));
	}
	.title {
		font-weight: 600;
	}
	.done .title {
		color: var(--fa-muted);
	}
	.note {
		flex-basis: 100%;
		font-size: 0.875em;
	}
</style>
