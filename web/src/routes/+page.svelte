<script lang="ts">
	import { mode } from '#lib/mode.svelte.ts';

	// Wording differs by mode only through the `wording` token.
	const emptyText = $derived(
		mode.tokens.wording === 'simple'
			? 'Nothing here yet.'
			: 'No plugins are turned on yet. An admin can turn them on in Settings.'
	);
</script>

<svelte:head>
	<title>Home · Family Assistant</title>
</svelte:head>

<h1>Home</h1>

<section class="card" aria-labelledby="cards-heading">
	<h2 id="cards-heading">Your cards</h2>
	<p class="muted">{emptyText}</p>
</section>
