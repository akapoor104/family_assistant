<!--
	Family view: the summary cards others share with the viewer, grouped by
	member or household. Only what the server returns is shown; a plugin that
	is private is not mentioned. A card links to the full screen only when the
	viewer has Full on it.
-->
<script lang="ts">
	import { explain, getJson, listPlugins, pluginHref, type PluginInfo } from '#lib/api.ts';
	import SummaryCard from '#lib/components/SummaryCard.svelte';
	import { mode } from '#lib/mode.svelte.ts';
	import { wording } from '#lib/people.ts';
	import type { FamilyCard } from '#lib/sharing.ts';

	let cards: FamilyCard[] = $state([]);
	let plugins: PluginInfo[] = $state([]);
	let loaded = $state(false);
	let error = $state('');

	$effect(() => {
		getJson<{ cards: FamilyCard[] }>('/api/family')
			.then((r) => (cards = r.cards))
			.catch((e) => (error = explain(e)))
			.finally(() => (loaded = true));
		listPlugins()
			.then((p) => (plugins = p))
			.catch(() => {});
	});

	interface Group {
		id: string;
		name: string;
		kind: string;
		cards: FamilyCard[];
	}

	const groups = $derived.by(() => {
		const by = new Map<string, Group>();
		for (const c of cards) {
			let g = by.get(c.subject);
			if (!g) {
				g = { id: c.subject, name: c.subject_name, kind: c.subject_kind, cards: [] };
				by.set(c.subject, g);
			}
			g.cards.push(c);
		}
		return [...by.values()];
	});

	/** The plugin's first screen for this mode, when the viewer has Full. */
	function href(c: FamilyCard): string | null {
		if (c.level !== 'full') return null;
		const view = plugins
			.find((p) => p.id === c.plugin)
			?.views.find((v) => !v.hide_in?.includes(mode.current));
		return view ? pluginHref(c.plugin, view.id, undefined, c.subject) : null;
	}
</script>

<h1>{wording('Family', 'My family')}</h1>
<p class="muted">
	{wording(
		'What other people have chosen to share with you. They decide; you only see what they allow.',
		'What your family shares with you.'
	)}
</p>

{#if error}<p class="error" role="alert">{error}</p>{/if}

{#if !loaded && !error}
	<p class="muted">Loading…</p>
{:else if loaded && !error && groups.length === 0}
	<section class="card">
		<p>
			{wording(
				'Nothing is shared with you yet. When someone shares a plugin with you, it appears here.',
				'Nothing is shared with you yet.'
			)}
		</p>
	</section>
{/if}

{#each groups as g (g.id)}
	<section aria-labelledby="fam-{g.id}" class="group">
		<h2 id="fam-{g.id}">
			{g.name}
			{#if g.kind === 'household'}<span class="muted tag">household</span>{/if}
		</h2>
		<div class="cards">
			{#each g.cards as c (c.plugin)}
				{@const link = href(c)}
				<SummaryCard card={c.summary} label={`${c.plugin_name}, ${g.name}`} title={c.plugin_name}>
					{#if link}
						<p><a class="open" href={link}>Open {c.plugin_name}</a></p>
					{/if}
				</SummaryCard>
			{/each}
		</div>
	</section>
{/each}

<style>
	.group {
		margin-bottom: calc(var(--fa-space) * 3);
	}
	.cards {
		display: grid;
		grid-template-columns: repeat(auto-fill, minmax(min(16rem, 100%), 1fr));
		gap: calc(var(--fa-space) * 2);
	}
	.tag {
		font-size: 0.8em;
		font-weight: normal;
	}
	.error {
		color: var(--fa-urgent);
	}
	.open {
		display: inline-flex;
		align-items: center;
		min-height: var(--fa-touch);
	}
</style>
