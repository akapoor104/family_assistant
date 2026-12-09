<!--
	Submits its fields' values, merged over `payload`, to `action`. Fields
	hidden in this mode are neither shown nor sent. Not drawn in read-only
	modes.
-->
<script lang="ts">
	import { untrack } from 'svelte';
	import { ActionState } from '../action.svelte.ts';
	import { fieldShown, nextHeading, viewContext } from '../context.ts';
	import { collect, initialValues, missing } from '../fields.ts';
	import type { Component, Field as FieldSpec, Payload } from '../types.ts';
	import Field from './Field.svelte';

	let { component: c }: { component: Component } = $props();
	const ctx = viewContext();
	const level = nextHeading();
	const act = new ActionState();
	const fields = $derived(((c.fields as FieldSpec[] | undefined) ?? []).filter((f) => fieldShown(f, ctx)));
	// Seeded once from the fields as first rendered; a new screen re-creates the form.
	let values: Payload = $state(untrack(() => initialValues((c.fields as FieldSpec[] | undefined) ?? [])));
	let problem = $state('');
	/** Labels of the fields the problem message names; they point at it. */
	let problemLabels: string[] = $state([]);
	const problemId = `fa-problem-${Math.random().toString(36).slice(2)}`;

	async function submit(event: SubmitEvent) {
		event.preventDefault();
		const empty = missing(fields, values);
		if (empty.length) {
			problem = `Please fill in: ${empty.join(', ')}.`;
			problemLabels = empty;
			return;
		}
		problem = '';
		problemLabels = [];
		const payload = { ...((c.payload as Payload | undefined) ?? {}), ...collect(fields, values) };
		await act.run(ctx.handlers, String(c.action), payload);
	}
</script>

{#if !ctx.tokens.readOnly}
	<form data-component="form" onsubmit={submit} novalidate>
		{#if c.title}<svelte:element this={`h${level}`} class="title">{c.title}</svelte:element>{/if}
		{#each fields as f (f.name)}
			<Field field={f} bind:value={values[f.name]} disabled={act.busy} invalid={problemLabels.includes(f.label)} problemId={problemId} />
		{/each}
		{#if problem}<p class="fa-error" id={problemId} role="alert">{problem}</p>{/if}
		{#if act.error}<p class="fa-error" role="alert">{act.error}</p>{/if}
		<div>
			<button type="submit" class="submit" disabled={act.busy} aria-busy={act.busy}>
				{c.submit_label ?? 'Save'}
			</button>
		</div>
	</form>
{/if}

<style>
	form {
		display: flex;
		flex-direction: column;
		gap: calc(var(--fa-space) * 1.5);
		background: var(--fa-surface);
		border: 1px solid var(--fa-border);
		border-radius: var(--fa-radius);
		padding: calc(var(--fa-space) * 2);
	}
	.title {
		margin: 0;
		font-size: 1.1em;
	}
	.submit {
		min-height: var(--fa-touch);
		padding: 0 calc(var(--fa-space) * 3);
		border-radius: var(--fa-radius);
		border: none;
		background: var(--fa-accent);
		color: var(--fa-on-accent);
		font-weight: 600;
		cursor: pointer;
	}
	.submit[disabled] {
		opacity: 0.6;
	}
</style>
