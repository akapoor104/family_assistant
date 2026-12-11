<script lang="ts">
	import { ApiError, explain, listPlugins, pluginHref, type PluginInfo } from '#lib/api.ts';
	import TodayList from '#lib/components/TodayList.svelte';
	import { mode } from '#lib/mode.svelte.ts';

	let plugins: PluginInfo[] | null = $state(null);
	let error = $state('');
	let signedOut = $state(false);

	$effect(() => {
		listPlugins()
			.then((p) => (plugins = p))
			.catch((e) => {
				plugins = [];
				signedOut = e instanceof ApiError && e.status === 401;
				error = explain(e);
			});
	});

	// Wording differs by mode only through the `wording` token.
	const emptyText = $derived(
		mode.tokens.wording === 'simple'
			? 'Nothing here yet.'
			: 'No plugins are turned on yet. An admin can turn them on in Settings.'
	);

	/** The first view not hidden in the current mode is the plugin's home. */
	function home(p: PluginInfo) {
		return p.views.find((v) => !v.hide_in?.includes(mode.current));
	}
</script>

<svelte:head>
	<title>Home · Family Assistant</title>
</svelte:head>

<h1>Home</h1>

<TodayList />

<section class="card" aria-labelledby="cards-heading">
	<h2 id="cards-heading">Your plugins</h2>
	{#if plugins === null}
		<p class="muted">Loading…</p>
	{:else if error}
		<p class="muted">{error}</p>
		{#if signedOut}
			<ul class="plugins">
				<li><a href="/auth/google/start">Sign in with Google</a></li>
				<li><a href="/pin">Sign in with a PIN</a></li>
			</ul>
		{/if}
	{:else if plugins.length === 0}
		<p class="muted">{emptyText}</p>
	{:else}
		<ul class="plugins">
			{#each plugins as p (p.id)}
				{@const v = home(p)}
				{#if v}
					<li>
						<a href={pluginHref(p.id, v.id)}>{p.name}</a>
						{#if mode.tokens.wording !== 'simple'}
							<span class="muted">{p.description}</span>
						{/if}
					</li>
				{/if}
			{/each}
		</ul>
	{/if}
</section>

<style>
	.plugins {
		list-style: none;
		padding: 0;
		margin: 0;
		display: grid;
		gap: var(--fa-space);
	}
	.plugins a {
		display: inline-flex;
		align-items: center;
		min-height: var(--fa-touch);
		font-weight: 600;
		margin-right: var(--fa-space);
	}
</style>
