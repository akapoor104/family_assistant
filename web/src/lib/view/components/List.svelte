<script lang="ts">
	import Node from '../Node.svelte';
	import { STATUS_LABEL, viewContext, words } from '../context.ts';
	import type { Component, ListItem } from '../types.ts';
	import More from './More.svelte';

	let { component: c }: { component: Component } = $props();
	const ctx = viewContext();
	const items = $derived((c.items as ListItem[] | undefined) ?? []);
	let expanded = $state(false);
	const visible = $derived(expanded ? items : items.slice(0, ctx.tokens.itemsPerScreen));
</script>

<div data-component="list">
	{#if items.length === 0}
		<p class="fa-muted">{words(c, String(c.empty_text ?? 'Nothing here yet.'), ctx)}</p>
	{:else}
		<ul>
			{#each visible as item, i (item.id ?? i)}
				{@const status = item.status ?? 'none'}
				<li class="fa-status-{status}" data-status={status}>
					<div class="main">
						{#if item.view && !ctx.tokens.readOnly}
							<button type="button" class="title link" onclick={() => ctx.handlers.navigate(item.view!, item.params ?? {})}>
								{item.title}
							</button>
						{:else}
							<span class="title">{item.title}</span>
						{/if}
						{#if item.subtitle}<span class="fa-muted">{item.subtitle}</span>{/if}
						{#if item.note}<span class="fa-muted note">{item.note}</span>{/if}
					</div>
					{#if STATUS_LABEL[status]}<span class="fa-badge">{STATUS_LABEL[status]}</span>{/if}
					{#if item.actions?.length && !ctx.tokens.readOnly}
						<div class="actions">
							{#each item.actions as action, j (j)}
								<Node component={action as unknown as Component} />
							{/each}
						</div>
					{/if}
				</li>
			{/each}
		</ul>
		<More hidden={items.length - visible.length} onshow={() => (expanded = true)} />
	{/if}
</div>

<style>
	ul {
		list-style: none;
		margin: 0;
		padding: 0;
	}
	li {
		display: flex;
		flex-wrap: wrap;
		align-items: center;
		gap: var(--fa-space);
		padding: var(--fa-space) 0 var(--fa-space) var(--fa-space);
		border-bottom: 1px solid var(--fa-border);
		border-left: calc(var(--fa-space) * 0.5) solid var(--fa-status, transparent);
		min-height: var(--fa-touch);
	}
	.main {
		flex: 1 1 12rem;
		display: flex;
		flex-direction: column;
	}
	.title {
		font-weight: 600;
	}
	.link {
		background: none;
		border: none;
		padding: 0;
		text-align: start;
		color: var(--fa-accent);
		text-decoration: underline;
		cursor: pointer;
		min-height: var(--fa-touch);
	}
	.note {
		font-size: 0.875em;
	}
	.actions {
		display: flex;
		flex-wrap: wrap;
		gap: var(--fa-space);
	}
</style>
