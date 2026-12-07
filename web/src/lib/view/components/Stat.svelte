<script lang="ts">
	import { STATUS_LABEL, formatNumber, viewContext, words } from '../context.ts';
	import type { Component } from '../types.ts';

	let { component: c }: { component: Component } = $props();
	const ctx = viewContext();
	const status = $derived(typeof c.status === 'string' ? c.status : 'none');
	const TREND: Record<string, [string, string]> = {
		up: ['↑', 'going up'],
		down: ['↓', 'going down'],
		flat: ['→', 'steady']
	};
	const trend = $derived(typeof c.trend === 'string' ? TREND[c.trend] : undefined);
</script>

<div class="stat fa-status-{status}" data-component="stat" data-status={status}>
	<span class="label fa-muted">{c.label}</span>
	<span class="value">
		{formatNumber(c.value)}{#if c.unit}<span class="unit"> {c.unit}</span>{/if}
		{#if trend}<span class="trend" title={trend[1]}><span aria-hidden="true">{trend[0]}</span><span class="fa-visually-hidden">, {trend[1]}</span></span>{/if}
	</span>
	{#if STATUS_LABEL[status]}<span class="fa-badge">{STATUS_LABEL[status]}</span>{/if}
	{#if c.note}<p class="fa-muted note">{words(c, String(c.note), ctx)}</p>{/if}
</div>

<style>
	.stat {
		display: flex;
		flex-direction: column;
		align-items: flex-start;
		gap: calc(var(--fa-space) * 0.25);
	}
	.value {
		font-size: 1.75em;
		font-weight: 700;
		line-height: 1.1;
		color: var(--fa-status, var(--fa-text));
	}
	.unit {
		font-size: 0.55em;
		font-weight: 400;
	}
	.trend {
		font-size: 0.6em;
		margin-left: calc(var(--fa-space) * 0.5);
	}
	.note {
		margin: 0;
	}
</style>
