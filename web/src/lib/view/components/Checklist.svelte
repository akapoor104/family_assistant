<!--
	Ticking an item runs the checklist's action with `item` and `checked`
	added to its payload. The tick shows at once and is undone if the action
	fails. Read-only modes show the ticks without controls.
-->
<script lang="ts">
	import { ActionState } from '../action.svelte.ts';
	import { viewContext } from '../context.ts';
	import type { Component, Payload } from '../types.ts';
	import More from './More.svelte';

	interface Item {
		id: string;
		label: string;
		checked: boolean;
		note?: string;
	}

	let { component: c }: { component: Component } = $props();
	const ctx = viewContext();
	const act = new ActionState();
	const items = $derived((c.items as Item[] | undefined) ?? []);
	let overrides: Record<string, boolean> = $state({});
	let expanded = $state(false);
	const visible = $derived(expanded ? items : items.slice(0, ctx.tokens.itemsPerScreen));
	const name = `fa-check-${Math.random().toString(36).slice(2)}`;

	function checked(item: Item): boolean {
		return overrides[item.id] ?? item.checked;
	}

	async function toggle(item: Item, value: boolean) {
		overrides[item.id] = value;
		const payload: Payload = { ...((c.payload as Payload | undefined) ?? {}), item: item.id, checked: value };
		const ok = await act.run(ctx.handlers, String(c.action), payload);
		if (!ok) overrides[item.id] = !value;
	}
</script>

<fieldset class="checklist" data-component="checklist">
	{#if c.title}<legend>{c.title}</legend>{/if}
	<ul>
		{#each visible as item (item.id)}
			<li>
				{#if ctx.tokens.readOnly}
					<span class="mark" aria-hidden="true">{checked(item) ? '✓' : '○'}</span>
					<span class:done={checked(item)}>{item.label}</span>
					<span class="fa-visually-hidden">{checked(item) ? '(done)' : '(not done)'}</span>
				{:else}
					<label>
						<input
							type="checkbox"
							name={`${name}-${item.id}`}
							checked={checked(item)}
							disabled={act.busy}
							onchange={(e) => toggle(item, e.currentTarget.checked)}
						/>
						<span class:done={checked(item)}>{item.label}</span>
					</label>
				{/if}
				{#if item.note}<span class="fa-muted note">{item.note}</span>{/if}
			</li>
		{/each}
	</ul>
	<More hidden={items.length - visible.length} onshow={() => (expanded = true)} />
	{#if act.error}<p class="fa-error" role="alert">{act.error}</p>{/if}
</fieldset>

<style>
	fieldset {
		border: none;
		margin: 0;
		padding: 0;
	}
	legend {
		font-weight: 600;
		padding: 0;
		margin-bottom: calc(var(--fa-space) * 0.5);
	}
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
		min-height: var(--fa-touch);
	}
	label {
		display: inline-flex;
		align-items: center;
		gap: var(--fa-space);
		min-height: var(--fa-touch);
		cursor: pointer;
	}
	input {
		width: calc(var(--fa-touch) * 0.5);
		height: calc(var(--fa-touch) * 0.5);
		min-height: 0;
		accent-color: var(--fa-accent);
	}
	.done {
		text-decoration: line-through;
		color: var(--fa-muted);
	}
	.note {
		font-size: 0.875em;
	}
</style>
