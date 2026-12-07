<!--
	The member's inbox: every item in full (the inbox is in the app), newest
	first. Nothing is kept in browser storage, so a shared device holds no
	notification content after the page closes. New items arrive over
	`/api/stream` as an id and severity only; the list is then reloaded.
-->
<script lang="ts">
	import { explain, getJson, postJson } from '#lib/api.ts';
	import { severityLabel, linkHref, type InboxItem, type InboxPage } from '#lib/notify.ts';
	import { wording } from '#lib/people.ts';

	let items = $state<InboxItem[] | null>(null);
	let cursor: string | null = $state(null);
	let showArchived = $state(false);
	let error = $state('');
	let busy = $state(false);

	const unread = $derived((items ?? []).filter((i) => !i.read && !i.archived).length);

	async function load(more = false) {
		error = '';
		try {
			const q = new URLSearchParams({ archived: String(showArchived) });
			if (more && cursor) q.set('before', cursor);
			const page = await getJson<InboxPage>(`/api/notifications?${q}`);
			items = more ? [...(items ?? []), ...page.items] : page.items;
			cursor = page.next_cursor ?? null;
		} catch (e) {
			error = explain(e);
			items ??= [];
		}
	}

	$effect(() => {
		void showArchived;
		load();
	});

	// A new item: reload the first page. The message carries no text.
	$effect(() => {
		if (typeof EventSource === 'undefined') return;
		const source = new EventSource('/api/stream');
		const reload = () => {
			if (!busy) load();
		};
		source.addEventListener('notification', reload);
		return () => source.close();
	});

	async function run(fn: () => Promise<unknown>) {
		busy = true;
		error = '';
		try {
			await fn();
			await load();
		} catch (e) {
			error = explain(e);
		} finally {
			busy = false;
		}
	}

	const toggleRead = (i: InboxItem) =>
		run(() => postJson(`/api/notifications/${encodeURIComponent(i.id)}/read`, { read: !i.read }));
	const toggleArchive = (i: InboxItem) =>
		run(() =>
			postJson(`/api/notifications/${encodeURIComponent(i.id)}/archive`, { archived: !i.archived })
		);
	const readAll = () => run(() => postJson('/api/notifications/read-all'));

	function when(iso: string): string {
		const d = new Date(iso);
		return Number.isNaN(d.getTime()) ? '' : d.toLocaleString();
	}
</script>

<section class="card" aria-labelledby="inbox-heading">
	<div class="top">
		<h1 id="inbox-heading">{wording('Inbox', 'Messages')}</h1>
		<span class="muted" aria-live="polite">{unread} {wording('unread', 'new')}</span>
	</div>

	<div class="tools">
		<button type="button" disabled={busy || unread === 0} onclick={readAll}>
			{wording('Mark all read', 'All read')}
		</button>
		<label class="check">
			<input type="checkbox" bind:checked={showArchived} />
			{wording('Show archived', 'Old messages')}
		</label>
	</div>

	{#if error}<p class="error" role="alert">{error}</p>{/if}

	{#if items === null}
		<p class="muted">Loading…</p>
	{:else if items.length === 0}
		<p class="muted">{wording('Nothing here yet.', 'No messages.')}</p>
	{:else}
		<ul class="items">
			{#each items as item (item.id)}
				<li>
					<article class:unread={!item.read} class={item.severity} aria-label={item.title}>
						<header>
							<span class="badge">{severityLabel(item.severity)}</span>
							{#if !item.read}<span class="badge new">New</span>{/if}
							<time class="muted" datetime={item.created_at}>{when(item.created_at)}</time>
						</header>
						<h2>{item.title}</h2>
						{#if item.body}<p>{item.body}</p>{/if}
						<footer>
							{#if linkHref(item)}
								<a href={linkHref(item)}>{wording('Open', 'Look')}</a>
							{/if}
							<button type="button" disabled={busy} onclick={() => toggleRead(item)}>
								{item.read ? 'Mark unread' : 'Mark read'}
							</button>
							<button type="button" disabled={busy} onclick={() => toggleArchive(item)}>
								{item.archived ? 'Restore' : 'Archive'}
							</button>
						</footer>
					</article>
				</li>
			{/each}
		</ul>
		{#if cursor}
			<button type="button" disabled={busy} onclick={() => load(true)}>Show older</button>
		{/if}
	{/if}
</section>

<style>
	.top {
		display: flex;
		flex-wrap: wrap;
		align-items: baseline;
		justify-content: space-between;
		gap: var(--fa-space);
	}

	h1,
	h2 {
		margin: 0;
	}

	h2 {
		font-size: 1.1em;
	}

	.tools {
		display: flex;
		flex-wrap: wrap;
		align-items: center;
		gap: var(--fa-space);
		margin: var(--fa-space) 0;
	}

	.check {
		display: flex;
		align-items: center;
		gap: var(--fa-space);
		min-height: var(--fa-touch);
	}

	.items {
		list-style: none;
		margin: 0 0 calc(var(--fa-space) * 2);
		padding: 0;
		display: grid;
		gap: var(--fa-space);
	}

	article {
		display: grid;
		gap: calc(var(--fa-space) / 2);
		padding: var(--fa-space) calc(var(--fa-space) * 1.5);
		border: 1px solid var(--fa-border);
		border-left-width: 6px;
		border-radius: var(--fa-radius);
	}

	article.unread {
		background: var(--fa-bg);
	}

	article.action_needed {
		border-left-color: var(--fa-attention);
	}

	article.urgent {
		border-left-color: var(--fa-urgent);
	}

	header,
	footer {
		display: flex;
		flex-wrap: wrap;
		align-items: center;
		gap: var(--fa-space);
	}

	p {
		margin: 0;
	}

	.badge {
		border: 1px solid var(--fa-border);
		border-radius: var(--fa-radius);
		padding: 0 var(--fa-space);
		font-size: 0.85em;
	}

	.badge.new {
		background: var(--fa-accent);
		color: var(--fa-on-accent);
	}

	.error {
		color: var(--fa-urgent);
	}

	footer a {
		display: inline-flex;
		align-items: center;
		min-height: var(--fa-touch);
	}

	button {
		border-radius: var(--fa-radius);
	}
</style>
