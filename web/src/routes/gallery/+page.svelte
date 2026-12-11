<!--
	Every view component in every mode, from the contract's example screens.
	For plugin authors and for checking the renderer by eye; actions are
	logged here instead of reaching a plugin.
-->
<script lang="ts">
	import { MODES, TOKENS, type Mode } from '#lib/modes.ts';
	import View from '#lib/view/View.svelte';
	import everyComponent from '#lib/view/samples/every-component.json';
	import vehicles from '#lib/view/samples/vehicles.json';
	import type { Component, FileRef, Payload, ViewHandlers } from '#lib/view/types.ts';

	const SAMPLES: Record<string, Component> = {
		'Every component': everyComponent as Component,
		Vehicles: vehicles as Component
	};

	let sample = $state('Every component');
	let shownModes: Mode[] | 'all' = $state('all');
	let log: string[] = $state([]);

	const modes = $derived(shownModes === 'all' ? [...MODES] : shownModes);

	function note(line: string) {
		log = [line, ...log].slice(0, 20);
	}

	const handlers: ViewHandlers = {
		async action(name: string, payload: Payload) {
			note(`action ${name} ${JSON.stringify(payload)}`);
			if (name === 'fail') throw new Error('The plugin refused that.');
		},
		navigate(view: string, params: Payload) {
			note(`open view ${view} ${JSON.stringify(params)}`);
		},
		async upload(file: File): Promise<FileRef> {
			note(`upload ${file.name}`);
			return { id: 'fil_01JGALLERY0000000000000000', name: file.name, type: file.type, size: file.size };
		},
		fileUrl: () => '#'
	};
</script>

<svelte:head>
	<title>View gallery · Family Assistant</title>
</svelte:head>

<h1>View gallery</h1>
<p class="muted">How plugin screens look in each mode. Buttons and forms here only write to the log below.</p>

<div class="controls card">
	<label>
		Screen
		<select bind:value={sample}>
			{#each Object.keys(SAMPLES) as name (name)}<option value={name}>{name}</option>{/each}
		</select>
	</label>
	<label>
		Modes
		<select
			value={shownModes === 'all' ? 'all' : shownModes[0]}
			onchange={(e) => {
				const v = e.currentTarget.value;
				shownModes = v === 'all' ? 'all' : [v as Mode];
			}}
		>
			<option value="all">All four</option>
			{#each MODES as m (m)}<option value={m}>{TOKENS[m].label}</option>{/each}
		</select>
	</label>
</div>

<div class="grid" class:single={modes.length === 1}>
	{#each modes as m (m)}
		<section aria-label="{TOKENS[m].label} mode">
			<h2>{TOKENS[m].label}</h2>
			{#key sample}
				<div class="frame">
					<View view={SAMPLES[sample]} mode={m} {handlers} />
				</div>
			{/key}
		</section>
	{/each}
</div>

<section class="card log" aria-live="polite">
	<h2>Log</h2>
	{#if log.length === 0}
		<p class="muted">Nothing yet.</p>
	{:else}
		<ol>
			{#each log as line, i (i)}<li><code>{line}</code></li>{/each}
		</ol>
	{/if}
</section>

<style>
	.controls {
		display: flex;
		flex-wrap: wrap;
		gap: calc(var(--fa-space) * 2);
		margin-bottom: calc(var(--fa-space) * 2);
	}
	label {
		display: flex;
		flex-direction: column;
		gap: calc(var(--fa-space) * 0.5);
	}
	.grid {
		display: grid;
		grid-template-columns: repeat(auto-fit, minmax(min(22rem, 100%), 1fr));
		gap: calc(var(--fa-space) * 2);
	}
	.frame {
		border: 1px solid var(--fa-border);
		border-radius: var(--fa-radius);
		overflow: hidden;
	}
	.frame :global(.fa-view) {
		padding: calc(var(--fa-space) * 2);
	}
	h2 {
		font-size: 1rem;
		margin: 0 0 calc(var(--fa-space) * 0.5);
	}
	.log {
		margin-top: calc(var(--fa-space) * 2);
	}
	.log ol {
		margin: 0;
		padding-left: calc(var(--fa-space) * 2.5);
	}
	code {
		word-break: break-all;
	}
</style>
