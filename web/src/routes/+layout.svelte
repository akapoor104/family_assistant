<script lang="ts">
	import '../app.css';
	import { page } from '$app/state';
	import Nav from '#lib/components/Nav.svelte';
	import { mode } from '#lib/mode.svelte.ts';
	import { applyMode } from '#lib/modes.ts';

	let { children } = $props();

	mode.load();

	$effect(() => {
		applyMode(document.documentElement, mode.current);
	});
</script>

<header>
	<span class="title">Family Assistant</span>
	<Nav path={page.url.pathname} />
</header>

<main>
	{@render children()}
</main>

<style>
	header {
		display: flex;
		flex-wrap: wrap;
		align-items: center;
		justify-content: space-between;
		gap: var(--fa-space);
		padding: var(--fa-space) calc(var(--fa-space) * 2);
		background: var(--fa-surface);
		border-bottom: 1px solid var(--fa-border);
	}

	.title {
		font-weight: 700;
	}

	main {
		max-width: 60rem;
		margin: 0 auto;
		padding: calc(var(--fa-space) * 2);
	}
</style>
