<!--
	A summary card (`schemas/summary-card.schema.json`): what a viewer gets
	when they may see a plugin at Summary. One component for the plugin screen
	and the Family view. Status shows as a word as well as a colour.
-->
<script lang="ts" module>
	export interface Card {
		status: string;
		headline: string;
		metrics?: { label: string; value: string }[];
	}
</script>

<script lang="ts">
	import type { Snippet } from 'svelte';
	import { STATUS_LABEL } from '#lib/view/context.ts';

	interface Props {
		card: Card;
		/** Accessible name of the card, such as the plugin's name. */
		label: string;
		/** A visible title; leave out when the page already shows one. */
		title?: string;
		/** Extra content below the card's text, such as a link. */
		children?: Snippet;
	}

	let { card, label, title, children }: Props = $props();
</script>

<section class="summary card fa-status-{card.status}" aria-label={label} data-status={card.status}>
	{#if title || STATUS_LABEL[card.status]}
		<div class="head">
			{#if title}<h3>{title}</h3>{/if}
			{#if STATUS_LABEL[card.status]}<span class="badge">{STATUS_LABEL[card.status]}</span>{/if}
		</div>
	{/if}
	<p class="headline">{card.headline}</p>
	{#if card.metrics?.length}
		<dl>
			{#each card.metrics as m (m.label)}
				<dt>{m.label}</dt>
				<dd>{m.value}</dd>
			{/each}
		</dl>
	{/if}
	{@render children?.()}
</section>

<style>
	.summary {
		border-left: calc(var(--fa-space) * 0.5) solid var(--status, var(--fa-border));
	}
	.fa-status-ok {
		--status: var(--fa-ok);
	}
	.fa-status-attention {
		--status: var(--fa-attention);
	}
	.fa-status-urgent {
		--status: var(--fa-urgent);
	}
	.head {
		display: flex;
		flex-wrap: wrap;
		justify-content: space-between;
		gap: var(--fa-space);
	}
	h3 {
		margin: 0;
	}
	.badge {
		color: var(--status, var(--fa-text));
		font-weight: 600;
	}
	.headline {
		margin: 0;
		font-weight: 600;
	}
	dl {
		display: grid;
		grid-template-columns: auto 1fr;
		gap: calc(var(--fa-space) / 2) var(--fa-space);
		margin: var(--fa-space) 0 0;
	}
	dd {
		margin: 0;
	}
</style>
