<!--
	Family feed: milestones, notes, requests to see more, and who uses what.
	The server decides what each viewer may see; this only shows it. Cheers and
	notes are small on purpose. Hubs (read-only modes) show and never write.
-->
<script lang="ts">
	import { deleteJson, explain, getJson, getMe, postJson, putJson } from '#lib/api.ts';
	import {
		FAMILY,
		headline,
		stateWords,
		when,
		type DiscoveryPlugin,
		type FeedEntry,
		type FeedPage,
		type FeedPeople
	} from '#lib/feed.ts';
	import { mode } from '#lib/mode.svelte.ts';
	import { wording } from '#lib/people.ts';

	let entries: FeedEntry[] = $state([]);
	let next: number | null = $state(null);
	let people: FeedPeople = $state({ members: [], households: [] });
	let discovery: DiscoveryPlugin[] = $state([]);
	let isChild = $state(false);
	let loaded = $state(false);
	let error = $state('');
	let announce = $state('');
	let busy = $state(false);

	let noteTo = $state(FAMILY);
	let noteText = $state('');

	const readOnly = $derived(mode.tokens.readOnly);
	const pending = $derived(entries.filter((e) => e.can_decide));
	const stream = $derived(entries.filter((e) => !e.can_decide));
	const others = $derived(
		discovery.flatMap((p) => p.users.map((u) => ({ plugin: p, user: u })))
	);

	async function load() {
		try {
			const me = await getMe();
			isChild = me.member.role === 'child';
			const [page, who, disc] = await Promise.all([
				getJson<FeedPage>('/api/feed'),
				getJson<FeedPeople>('/api/feed/people'),
				getJson<{ plugins: DiscoveryPlugin[] }>('/api/feed/discovery')
			]);
			entries = page.entries;
			next = page.next_before;
			people = who;
			discovery = disc.plugins;
		} catch (e) {
			error = explain(e);
		} finally {
			loaded = true;
		}
	}

	$effect(() => {
		load();
	});

	async function more() {
		if (next === null) return;
		try {
			const page = await getJson<FeedPage>(`/api/feed?before=${next}`);
			entries = [...entries, ...page.entries];
			next = page.next_before;
		} catch (e) {
			error = explain(e);
		}
	}

	/** Runs a change, then says what happened or why not. */
	async function act(done: string, run: () => Promise<unknown>) {
		busy = true;
		error = '';
		try {
			await run();
			announce = done;
			await load();
		} catch (e) {
			error = explain(e);
		} finally {
			busy = false;
		}
	}

	function replace(updated: FeedEntry) {
		entries = entries.map((e) => (e.item.id === updated.item.id ? updated : e));
	}

	async function cheer(e: FeedEntry) {
		busy = true;
		error = '';
		const path = `/api/feed/${encodeURIComponent(e.item.id)}/cheer`;
		try {
			replace(e.cheered_by_me ? await deleteJson<FeedEntry>(path) : await postJson<FeedEntry>(path));
			announce = e.cheered_by_me ? 'Cheer taken back.' : 'Cheered.';
		} catch (err) {
			error = explain(err);
		} finally {
			busy = false;
		}
	}

	async function sendNote(ev: SubmitEvent) {
		ev.preventDefault();
		const text = noteText.trim();
		if (!text) return;
		await act('Note sent.', async () => {
			await postJson('/api/feed/notes', { to: noteTo, text });
			noteText = '';
		});
	}

	const answer = (e: FeedEntry, verb: 'approve' | 'decline') =>
		act(verb === 'approve' ? 'Approved.' : 'Declined.', () =>
			postJson(`/api/feed/asks/${encodeURIComponent(e.item.id)}/${verb}`)
		);

	const setDiscoverable = (p: DiscoveryPlugin, on: boolean) =>
		act(on ? `Others can see that you use ${p.name}.` : `${p.name} is no longer listed.`, () =>
			putJson(`/api/feed/discovery/${encodeURIComponent(p.id)}`, { discoverable: on })
		);

	const askToSee = (plugin: DiscoveryPlugin, user: { id: string; name: string }) =>
		act(`Asked ${user.name}.`, () =>
			postJson('/api/feed/asks', { to: user.id, plugin: plugin.id, level: 'summary' })
		);
</script>

<h1>{wording('Feed', 'Family news')}</h1>
<p class="muted">
	{wording(
		'Milestones, notes and requests from your family. Each person decides what is shared.',
		'News and notes from your family.'
	)}
</p>

{#if error}<p class="error" role="alert">{error}</p>{/if}
<p class="visually-hidden" role="status" aria-live="polite">{announce}</p>

{#if !readOnly}
	<section class="card" aria-labelledby="note-h">
		<h2 id="note-h">{wording('Write a note', 'Say something')}</h2>
		<form onsubmit={sendNote}>
			<label>
				To
				<select bind:value={noteTo}>
					<option value={FAMILY}>The whole family</option>
					{#each people.households as h (h.id)}
						<option value={h.id}>{h.name} (household)</option>
					{/each}
					{#each people.members as m (m.id)}
						<option value={m.id}>{m.name}</option>
					{/each}
				</select>
			</label>
			<label>
				Note
				<textarea bind:value={noteText} maxlength="1000" rows="3"></textarea>
			</label>
			<button type="submit" disabled={busy || !noteText.trim()}>Send</button>
		</form>
	</section>
{/if}

{#if pending.length > 0}
	<section aria-labelledby="ask-h">
		<h2 id="ask-h">{wording('Waiting for your answer', 'Please answer')}</h2>
		<ul class="items">
			{#each pending as e (e.item.id)}
				<li class="card">
					<p><strong>{headline(e)}</strong></p>
					<p class="muted">{when(e.item.at)}</p>
					{#if !readOnly}
						<div class="row">
							<button type="button" disabled={busy} onclick={() => answer(e, 'approve')}>
								Approve
							</button>
							<button type="button" class="plain" disabled={busy} onclick={() => answer(e, 'decline')}>
								Decline
							</button>
						</div>
					{/if}
				</li>
			{/each}
		</ul>
	</section>
{/if}

<section aria-labelledby="feed-h">
	<h2 id="feed-h">Latest</h2>
	{#if !loaded && !error}
		<p class="muted">Loading…</p>
	{:else if loaded && stream.length === 0}
		<p class="card">{wording('Nothing here yet.', 'Nothing yet.')}</p>
	{/if}
	<ul class="items">
		{#each stream as e (e.item.id)}
			{@const cheers = e.item.reactions?.length ?? 0}
			<li class="card" data-kind={e.item.kind}>
				<p><strong>{headline(e)}</strong></p>
				{#if e.item.kind === 'note'}
					<p class="note">{e.item.text}</p>
				{:else if e.item.kind === 'ask_to_see'}
					<p>{stateWords(e.item.state)}</p>
				{/if}
				<p class="muted">{when(e.item.at)}</p>
				{#if e.item.kind !== 'ask_to_see'}
					<button
						type="button"
						class="plain"
						aria-pressed={e.cheered_by_me}
						disabled={busy || readOnly}
						onclick={() => cheer(e)}
					>
						{e.cheered_by_me ? 'Cheered' : 'Cheer'}{cheers > 0 ? ` · ${cheers}` : ''}
					</button>
				{/if}
			</li>
		{/each}
	</ul>
	{#if next !== null}
		<button type="button" class="plain" onclick={more}>Older</button>
	{/if}
</section>

<section aria-labelledby="disc-h">
	<h2 id="disc-h">Discover</h2>
	<p class="muted">
		{wording(
			'What is available to the family, and who has said they use it. This shows no data.',
			'What your family uses.'
		)}
	</p>
	{#if others.length > 0}
		<ul class="items">
			{#each others as o (o.plugin.id + o.user.id)}
				<li class="card row">
					<span>{o.user.name} uses {o.plugin.name}</span>
					{#if !readOnly}
						<button type="button" class="plain" disabled={busy} onclick={() => askToSee(o.plugin, o.user)}>
							Ask to see
						</button>
					{/if}
				</li>
			{/each}
		</ul>
	{/if}
	<ul class="items">
		{#each discovery as p (p.id)}
			<li class="card">
				<p>
					<strong>{p.name}</strong>
					<span class="muted">{p.description}</span>
				</p>
				{#if p.on && !isChild && !readOnly}
					<label class="check">
						<input
							type="checkbox"
							checked={p.discoverable}
							disabled={busy}
							onchange={(ev) => setDiscoverable(p, ev.currentTarget.checked)}
						/>
						Let the family see that I use {p.name}
					</label>
				{/if}
			</li>
		{/each}
	</ul>
</section>

<style>
	.items {
		list-style: none;
		margin: 0 0 calc(var(--fa-space) * 3);
		padding: 0;
		display: grid;
		gap: calc(var(--fa-space) * 1.5);
	}
	form {
		display: grid;
		gap: var(--fa-space);
		max-width: 40rem;
	}
	label {
		display: grid;
		gap: calc(var(--fa-space) / 2);
	}
	label.check {
		display: flex;
		align-items: center;
		gap: var(--fa-space);
		min-height: var(--fa-touch);
	}
	textarea,
	select {
		font: inherit;
		min-height: var(--fa-touch);
	}
	.row {
		display: flex;
		align-items: center;
		gap: var(--fa-space);
		flex-wrap: wrap;
	}
	.note {
		white-space: pre-wrap;
	}
	button {
		min-height: var(--fa-touch);
		min-width: var(--fa-touch);
	}
	.error {
		color: var(--fa-urgent);
	}
	.visually-hidden {
		position: absolute;
		width: 1px;
		height: 1px;
		overflow: hidden;
		clip-path: inset(50%);
	}
</style>
