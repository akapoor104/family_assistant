<!-- Research sources. Only https links are shown; they open in a new tab. -->
<script lang="ts">
	import { safeHttpsUrl } from '../context.ts';
	import type { Component } from '../types.ts';

	let { component: c }: { component: Component } = $props();
	const items = $derived(
		((c.items as { title: string; url: string }[] | undefined) ?? [])
			.map((s) => ({ title: s.title, url: safeHttpsUrl(s.url) }))
			.filter((s): s is { title: string; url: string } => s.url !== undefined)
	);
</script>

<div class="sources" data-component="sources">
	<strong>{c.title ?? 'Sources'}</strong>
	<ul>
		{#each items as s, i (i)}
			<li>
				<a href={s.url} target="_blank" rel="noopener noreferrer external">{s.title}{" "}<span class="fa-visually-hidden">(opens in a new tab)</span></a>
				<span class="fa-muted host">({new URL(s.url).hostname})</span>
			</li>
		{/each}
	</ul>
</div>

<style>
	ul {
		margin: calc(var(--fa-space) * 0.5) 0 0;
		padding-left: calc(var(--fa-space) * 2.5);
	}
	li a {
		display: inline-block;
		min-height: var(--fa-touch);
		line-height: var(--fa-touch);
	}
	.host {
		font-size: 0.875em;
	}
</style>
