<!--
	A confirmation card: what will be saved, with confirm and edit. Read-only
	modes show the lines without the buttons.
-->
<script lang="ts">
	import { ActionState } from '../action.svelte.ts';
	import { nextHeading, viewContext } from '../context.ts';
	import type { Component, Payload } from '../types.ts';

	let { component: c }: { component: Component } = $props();
	const ctx = viewContext();
	const level = nextHeading();
	const act = new ActionState();
	const lines = $derived((c.lines as { label: string; value: string }[] | undefined) ?? []);
	const edit = $derived(c.edit as { view: string; params?: Payload } | undefined);
</script>

<div class="confirm" data-component="confirm">
	<svelte:element this={`h${level}`} class="title">{c.title}</svelte:element>
	<dl>
		{#each lines as line, i (i)}
			<div class="line">
				<dt>{line.label}</dt>
				<dd>{line.value}</dd>
			</div>
		{/each}
	</dl>
	{#if !ctx.tokens.readOnly}
		<div class="buttons">
			<button
				type="button"
				class="primary"
				disabled={act.busy}
				aria-busy={act.busy}
				onclick={() => act.run(ctx.handlers, String(c.action), (c.payload as Payload | undefined) ?? {})}
			>
				{c.confirm_label ?? 'Confirm'}
			</button>
			{#if edit}
				<button type="button" class="secondary" onclick={() => ctx.handlers.navigate(edit.view, edit.params ?? {})}>Edit</button>
			{/if}
		</div>
		{#if act.error}<p class="fa-error" role="alert">{act.error}</p>{/if}
	{/if}
</div>

<style>
	.confirm {
		background: var(--fa-surface);
		border: 2px solid var(--fa-accent);
		border-radius: var(--fa-radius);
		padding: calc(var(--fa-space) * 2);
	}
	.title {
		margin: 0 0 var(--fa-space);
		font-size: 1.15em;
	}
	dl {
		margin: 0 0 calc(var(--fa-space) * 1.5);
	}
	.line {
		display: flex;
		gap: var(--fa-space);
		padding: calc(var(--fa-space) * 0.5) 0;
		border-bottom: 1px solid var(--fa-border);
	}
	dt {
		color: var(--fa-muted);
		min-width: 8em;
	}
	dd {
		margin: 0;
		font-weight: 600;
	}
	.buttons {
		display: flex;
		flex-wrap: wrap;
		gap: var(--fa-space);
	}
	button {
		min-height: var(--fa-touch);
		padding: 0 calc(var(--fa-space) * 3);
		border-radius: var(--fa-radius);
		border: 1px solid var(--fa-accent);
		font-weight: 600;
		cursor: pointer;
	}
	.primary {
		background: var(--fa-accent);
		color: var(--fa-on-accent);
	}
	.secondary {
		background: var(--fa-surface);
		color: var(--fa-accent);
	}
</style>
