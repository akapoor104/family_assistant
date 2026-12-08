<script lang="ts">
	import '../app.css';
	import { page } from '$app/state';
	import Nav from '#lib/components/Nav.svelte';
	import IntakeBox from '#lib/components/IntakeBox.svelte';
	import { getMe } from '#lib/api.ts';
	import { mode } from '#lib/mode.svelte.ts';
	import { applyMode, isMode } from '#lib/modes.ts';

	let { children } = $props();
	/** The intake box is for signed-in members only. */
	let signedIn = $state(false);

	mode.load();
	// The member's own mode, kept on the server (a guardian sets a child's), wins
	// over what this browser remembered. Signed out, the remembered mode stays.
	getMe()
		.then((me) => {
			signedIn = true;
			if (isMode(me.member.mode)) mode.set(me.member.mode);
		})
		.catch(() => {});

	$effect(() => {
		applyMode(document.documentElement, mode.current);
	});
</script>

<header>
	<span class="title">Family Assistant</span>
	<Nav path={page.url.pathname} />
</header>

{#if signedIn}
	<IntakeBox />
{/if}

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
