<!--
	Who looked at, or changed, one subject's data (`GET /api/audit`), newest
	first, a page at a time. Never shows content, only what was done.
-->
<script lang="ts">
	import { explain, getJson, listPlugins } from '#lib/api.ts';
	import { mode } from '#lib/mode.svelte.ts';
	import { wording } from '#lib/people.ts';
	import { actionWords, viaWords, when, type AuditEntry, type AuditPage } from '#lib/sharing.ts';

	interface Props {
		/** Member or household id. */
		subject: string;
		/** Heading, e.g. "Who looked at my data". */
		title: string;
		/** Level of the heading; Settings sections use 2, nested ones 3. */
		level?: 2 | 3;
	}

	let { subject, title, level = 2 }: Props = $props();

	let entries: AuditEntry[] = $state([]);
	let next: number | null = $state(null);
	let loaded = $state(false);
	let error = $state('');
	let busy = $state(false);
	let names: Record<string, string> = $state({});

	const pageSize = $derived(Math.max(mode.tokens.itemsPerScreen * 2, 10));

	async function load(before: number | null) {
		busy = true;
		error = '';
		try {
			const q = new URLSearchParams({ subject, limit: String(pageSize) });
			if (before !== null) q.set('before', String(before));
			const page = await getJson<AuditPage>(`/api/audit?${q}`);
			entries = before === null ? page.entries : [...entries, ...page.entries];
			next = page.next_before ?? null;
			loaded = true;
		} catch (e) {
			error = explain(e);
		} finally {
			busy = false;
		}
	}

	$effect(() => {
		void subject;
		entries = [];
		next = null;
		loaded = false;
		load(null);
		listPlugins()
			.then((ps) => (names = Object.fromEntries(ps.map((p) => [p.id, p.name]))))
			.catch(() => {});
	});

	const plugin = (id: string | null | undefined) => (id ? (names[id] ?? id) : '');
</script>

<section aria-labelledby="audit-{subject}">
	<svelte:element this={`h${level}`} id="audit-{subject}">{title}</svelte:element>
	{#if error}<p class="error" role="alert">{error}</p>{/if}
	{#if !loaded && !error}
		<p class="muted">Loading…</p>
	{:else if loaded && entries.length === 0}
		<p class="muted">
			{wording('Nobody has looked at this yet.', 'Nobody has looked yet.')}
		</p>
	{:else}
		<ul>
			{#each entries as e (e.id)}
				<li>
					<time datetime={e.at}>{when(e.at)}</time>
					<span class="what">
						<strong>{e.actor?.name ?? 'The system'}</strong>
						{actionWords(e.action)}{e.plugin ? ` ${plugin(e.plugin)}` : ''}
						{#if viaWords(e.via)}<span class="muted">({viaWords(e.via)})</span>{/if}
					</span>
					{#if e.detail}<span class="detail muted">{e.detail}</span>{/if}
				</li>
			{/each}
		</ul>
		{#if next !== null && !mode.tokens.readOnly}
			<button type="button" disabled={busy} onclick={() => load(next)}>
				{wording('Show older', 'Show more')}
			</button>
		{/if}
	{/if}
</section>

<style>
	ul {
		list-style: none;
		margin: 0 0 var(--fa-space);
		padding: 0;
		display: grid;
		gap: var(--fa-space);
	}
	li {
		display: grid;
		gap: calc(var(--fa-space) / 4);
		padding-bottom: var(--fa-space);
		border-bottom: 1px solid var(--fa-border);
	}
	time {
		color: var(--fa-muted);
	}
	.error {
		color: var(--fa-urgent);
	}
	button {
		min-height: var(--fa-touch);
		min-width: var(--fa-touch);
		border-radius: var(--fa-radius);
	}
</style>
