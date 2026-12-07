<script lang="ts">
	import ModePicker from '#lib/components/ModePicker.svelte';
	import PluginAdmin from '#lib/components/PluginAdmin.svelte';
	import { mode } from '#lib/mode.svelte.ts';

	// Sections from ARCHITECTURE section 12; each arrives with its own work package.
	const upcoming = [
		'Members',
		'Households',
		'Sharing',
		'Delegates',
		'Devices',
		'Budget',
		'Backup'
	];
</script>

<svelte:head>
	<title>Settings · Family Assistant</title>
</svelte:head>

<h1>Settings</h1>

<div class="stack">
	<section class="card">
		<ModePicker value={mode.current} onchange={(m) => mode.set(m)} />
	</section>

	<PluginAdmin />

	<section class="card" aria-labelledby="later-heading">
		<h2 id="later-heading">Coming later</h2>
		<ul>
			{#each upcoming as name (name)}
				<li class="muted">{name}</li>
			{/each}
		</ul>
	</section>

	<section class="card" aria-labelledby="authors-heading">
		<h2 id="authors-heading">For plugin authors</h2>
		<p><a href="/gallery">View gallery</a>: every screen component in every mode.</p>
	</section>
</div>

<style>
	.stack {
		display: grid;
		gap: calc(var(--fa-space) * 2);
	}
</style>
