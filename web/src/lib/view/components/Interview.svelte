<!--
	A guided interview: one step at a time. "Next" saves the answers so far
	with `save_action` (when given) so a member can stop and come back;
	"Finish" sends every answer to `action`. Not drawn in read-only modes.
-->
<script lang="ts">
	import { untrack } from 'svelte';
	import { ActionState } from '../action.svelte.ts';
	import { fieldShown, nextHeading, viewContext, words } from '../context.ts';
	import { collect, initialValues, missing } from '../fields.ts';
	import type { Component, Field as FieldSpec, Payload } from '../types.ts';
	import Field from './Field.svelte';

	interface Step {
		id: string;
		title: string;
		text?: string;
		simple_text?: string;
		fields: FieldSpec[];
	}

	let { component: c }: { component: Component } = $props();
	const ctx = viewContext();
	const level = nextHeading();
	const act = new ActionState();
	// The steps, start and saved answers are read once; a new screen re-creates the interview.
	const steps = untrack(() => (c.steps as Step[] | undefined) ?? []);
	const start = untrack(() => steps.findIndex((s) => s.id === c.start_step));
	let index = $state(start >= 0 ? start : 0);
	let values: Payload = $state(
		untrack(() =>
			initialValues(
				steps.flatMap((s) => s.fields),
				(c.values as Payload | undefined) ?? {}
			)
		)
	);
	let problem = $state('');
	/** Labels of the fields the problem message names; they point at it. */
	let problemLabels: string[] = $state([]);
	const problemId = `fa-problem-${Math.random().toString(36).slice(2)}`;
	const step = $derived(steps[index]);
	const fields = $derived(step ? step.fields.filter((f) => fieldShown(f, ctx)) : []);
	const last = $derived(index === steps.length - 1);
	const base = $derived((c.payload as Payload | undefined) ?? {});
	const allShown = $derived(steps.flatMap((s) => s.fields).filter((f) => fieldShown(f, ctx)));

	async function next(event: SubmitEvent) {
		event.preventDefault();
		const empty = missing(fields, values);
		if (empty.length) {
			problem = `Please fill in: ${empty.join(', ')}.`;
			problemLabels = empty;
			return;
		}
		problem = '';
		problemLabels = [];
		const answers = collect(allShown, values);
		if (last) {
			await act.run(ctx.handlers, String(c.action), { ...base, ...answers });
			return;
		}
		if (typeof c.save_action === 'string') {
			const saved = await act.run(ctx.handlers, c.save_action, { ...base, step: step.id, values: answers });
			if (!saved) return;
		}
		index += 1;
	}
</script>

{#if !ctx.tokens.readOnly && step}
	<form class="interview" data-component="interview" onsubmit={next} novalidate>
		{#if c.title}<svelte:element this={`h${level}`} class="title">{c.title}</svelte:element>{/if}
		<p class="fa-muted progress" aria-live="polite">Step {index + 1} of {steps.length}: {step.title}</p>
		{#if step.text || step.simple_text}
			<p>{words(step, step.text ?? step.simple_text ?? '', ctx)}</p>
		{/if}
		{#key index}
			{#each fields as f (f.name)}
				<Field field={f} bind:value={values[f.name]} disabled={act.busy} invalid={problemLabels.includes(f.label)} problemId={problemId} />
			{/each}
		{/key}
		{#if problem}<p class="fa-error" id={problemId} role="alert">{problem}</p>{/if}
		{#if act.error}<p class="fa-error" role="alert">{act.error}</p>{/if}
		<div class="nav">
			{#if index > 0}
				<button type="button" class="secondary" disabled={act.busy} onclick={() => (index -= 1)}>Back</button>
			{/if}
			<button type="submit" class="primary" disabled={act.busy} aria-busy={act.busy}>{last ? 'Finish' : 'Next'}</button>
		</div>
	</form>
{/if}

<style>
	.interview {
		display: flex;
		flex-direction: column;
		gap: calc(var(--fa-space) * 1.5);
		background: var(--fa-surface);
		border: 1px solid var(--fa-border);
		border-radius: var(--fa-radius);
		padding: calc(var(--fa-space) * 2);
	}
	.title,
	p {
		margin: 0;
	}
	.nav {
		display: flex;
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
