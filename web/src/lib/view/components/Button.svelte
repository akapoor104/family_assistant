<!--
	Runs an action or opens a view. With `confirm`, asks first (inline, not a
	browser dialog). Not drawn in read-only modes.
-->
<script lang="ts">
	import { ActionState } from '../action.svelte.ts';
	import { viewContext, words } from '../context.ts';
	import type { Button, Component } from '../types.ts';

	let { component }: { component: Component } = $props();
	const c = $derived(component as unknown as Button);
	const ctx = viewContext();
	const act = new ActionState();
	let asking = $state(false);

	async function go() {
		if (c.view) {
			ctx.handlers.navigate(c.view, c.params ?? {});
			return;
		}
		if (c.action) {
			asking = false;
			await act.run(ctx.handlers, c.action, c.payload ?? {});
		}
	}

	function click() {
		if (c.confirm && c.action) asking = true;
		else void go();
	}
</script>

{#if !ctx.tokens.readOnly}
	<span class="button-wrap" data-component="button">
		{#if asking}
			<span class="ask" role="group" aria-label="Confirm">
				<span>{c.confirm}</span>
				<button type="button" class="btn danger" onclick={go}>Yes</button>
				<button type="button" class="btn secondary" onclick={() => (asking = false)}>Cancel</button>
			</span>
		{:else}
			<button
				type="button"
				class="btn {c.style ?? (c.view ? 'secondary' : 'primary')}"
				aria-busy={act.busy}
				disabled={act.busy}
				onclick={click}
			>
				{words(c, c.label, ctx)}
			</button>
		{/if}
		{#if act.error}<span class="fa-error" role="alert">{act.error}</span>{/if}
	</span>
{/if}

<style>
	.button-wrap {
		display: inline-flex;
		flex-direction: column;
		align-items: flex-start;
	}
	.ask {
		display: inline-flex;
		flex-wrap: wrap;
		align-items: center;
		gap: var(--fa-space);
	}
	.btn {
		min-height: var(--fa-touch);
		min-width: var(--fa-touch);
		padding: 0 calc(var(--fa-space) * 2);
		border-radius: var(--fa-radius);
		border: 1px solid var(--fa-accent);
		cursor: pointer;
		font-weight: 600;
	}
	.primary {
		background: var(--fa-accent);
		color: var(--fa-on-accent);
	}
	.secondary {
		background: var(--fa-surface);
		color: var(--fa-accent);
	}
	.danger {
		background: var(--fa-surface);
		color: var(--fa-urgent);
		border-color: var(--fa-urgent);
	}
	.btn[disabled] {
		opacity: 0.6;
		cursor: progress;
	}
</style>
