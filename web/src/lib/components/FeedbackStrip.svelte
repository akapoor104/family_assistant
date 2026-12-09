<!--
	The feedback strip under a plugin screen shown at Full (WP-6.7). For
	someone other than the owner: a comment box, a cheer button and what has
	been left. For the owner: only what was left. The server decides, on every
	request, who may leave anything; a viewer who may not read the list gets
	no strip at all.
-->
<script lang="ts">
	import { explain, getJson, postJson } from '#lib/api.ts';
	import { MAX_COMMENT, type FeedbackItem, type FeedbackList } from '#lib/feedback.ts';
	import { when } from '#lib/feed.ts';
	import { mode } from '#lib/mode.svelte.ts';
	import { wording } from '#lib/people.ts';

	interface Props {
		plugin: string;
		view: string;
		/** Whose data; the viewer's own when empty. */
		subject?: string;
	}
	let { plugin, view, subject = '' }: Props = $props();

	let list = $state<FeedbackList | null>(null);
	let text = $state('');
	let error = $state('');
	let announce = $state('');
	let busy = $state(false);

	const path = $derived(
		`/api/plugins/${encodeURIComponent(plugin)}/view/${encodeURIComponent(view)}/feedback` +
			(subject ? `?subject=${encodeURIComponent(subject)}` : '')
	);
	// Read-only modes (the hub) show and never write.
	const canLeave = $derived(!!list?.can_leave && !mode.tokens.readOnly);
	const show = $derived(list !== null && (list.can_leave || list.items.length > 0));

	async function load() {
		try {
			list = await getJson<FeedbackList>(path);
		} catch {
			// Not allowed, or nothing to show: no strip.
			list = null;
		}
	}

	$effect(() => {
		void path;
		load();
	});

	async function leave(body: { kind: 'comment'; text: string } | { kind: 'cheer' }, done: string) {
		busy = true;
		error = '';
		try {
			await postJson<FeedbackItem>(path, body);
			announce = done;
			if (body.kind === 'comment') text = '';
			await load();
		} catch (e) {
			error = explain(e);
		} finally {
			busy = false;
		}
	}

	function who(item: FeedbackItem): string {
		return list?.names[item.from] ?? 'Someone';
	}
</script>

{#if show && list}
	<section class="strip card" aria-labelledby="fb-h-{plugin}-{view}">
		<h2 id="fb-h-{plugin}-{view}">
			{list.owner
				? wording('What others left here', 'What people said')
				: wording('Leave a comment or a cheer', 'Say something nice')}
		</h2>
		{#if canLeave}
			<form
				onsubmit={(e) => {
					e.preventDefault();
					if (text.trim()) leave({ kind: 'comment', text: text.trim() }, 'Comment sent.');
				}}
			>
				<label>
					<span>Comment</span>
					<textarea bind:value={text} maxlength={MAX_COMMENT} rows="3"></textarea>
				</label>
				<div class="row">
					<button type="submit" disabled={busy || !text.trim()}>Send comment</button>
					<button
						type="button"
						class="plain"
						disabled={busy}
						onclick={() => leave({ kind: 'cheer' }, 'Cheer sent.')}
					>
						Cheer
					</button>
				</div>
			</form>
		{/if}
		{#if error}<p class="error" role="alert">{error}</p>{/if}
		<p class="visually-hidden" role="status" aria-live="polite">{announce}</p>
		{#if list.items.length === 0}
			<p class="muted">{wording('Nothing left here yet.', 'Nothing yet.')}</p>
		{:else}
			<ul class="items">
				{#each list.items as item (item.id)}
					<li data-kind={item.kind}>
						<p>
							<strong>{who(item)}</strong>
							{#if item.kind === 'cheer'}cheered{:else}said{/if}
							<span class="muted">· {when(item.at)}</span>
						</p>
						{#if item.kind === 'comment'}<p class="text">{item.text}</p>{/if}
					</li>
				{/each}
			</ul>
		{/if}
	</section>
{/if}

<style>
	.strip {
		margin-top: calc(var(--fa-space) * 3);
		display: grid;
		gap: var(--fa-space);
	}
	.items {
		list-style: none;
		margin: 0;
		padding: 0;
		display: grid;
		gap: var(--fa-space);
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
	textarea {
		font: inherit;
		min-height: var(--fa-touch);
	}
	.row {
		display: flex;
		align-items: center;
		gap: var(--fa-space);
		flex-wrap: wrap;
	}
	.text {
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
