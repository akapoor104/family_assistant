<script lang="ts">
	import Sharing from '#lib/components/Sharing.svelte';
</script>

<svelte:head>
	<title>Sharing · Family Assistant</title>
</svelte:head>

<p><a href="/settings">Back to Settings</a></p>
<h1>Sharing</h1>

<div class="stack">
	<Sharing />
</div>

<style>
	.stack {
		display: grid;
		gap: calc(var(--fa-space) * 2);
	}
</style>
