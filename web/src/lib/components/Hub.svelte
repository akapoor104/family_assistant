<!--
	The hub page (WP-6.2; DESIGN_SPEC section 8, "Hub dashboard"): a wall
	display's glanceable, read-only view of one household. A clock from the
	server's time, today's tasks and summary cards. No navigation, no intake,
	no voice, no buttons. It asks again every minute and keeps no copy of what
	it was told: nothing is stored in the browser, and the API answers
	`no-store`.
-->
<script lang="ts">
	import { ApiError, explain, getJson } from '#lib/api.ts';
	import SummaryCard from '#lib/components/SummaryCard.svelte';
	import { REFRESH_MS, clockText, type HubPage } from '#lib/hub.ts';
	import { TOKENS } from '#lib/modes.ts';
	import { severityLabel, type Severity } from '#lib/notify.ts';

	interface Props {
		/** Test seam: how often to ask again. */
		refreshMs?: number;
	}
	let { refreshMs = REFRESH_MS }: Props = $props();

	let data = $state<HubPage | null>(null);
	/** The display's credential is missing or was revoked. */
	let signedOut = $state(false);
	let error = $state('');
	/** Server time at the last answer, and the local time it arrived. */
	let serverAt = 0;
	let arrivedAt = 0;
	let tick = $state(0);

	async function load() {
		try {
			const next = await getJson<HubPage>('/api/hub');
			serverAt = new Date(next.now).getTime();
			arrivedAt = Date.now();
			data = next;
			error = '';
			signedOut = false;
		} catch (e) {
			if (e instanceof ApiError && e.status === 401) {
				signedOut = true;
				data = null;
			} else {
				// Keep showing the last page; say that it may be old.
				error = explain(e);
			}
		}
	}

	$effect(() => {
		load();
		const poll = setInterval(() => {
			if (!signedOut) load();
		}, refreshMs);
		const clock = setInterval(() => (tick = Date.now()), 5000);
		return () => {
			clearInterval(poll);
			clearInterval(clock);
		};
	});

	const clock = $derived.by(() => {
		void tick;
		if (!data) return null;
		return clockText(new Date(serverAt + (Date.now() - arrivedAt)), data.timezone);
	});

	const limit = TOKENS.hub.itemsPerScreen;
	const shownTasks = $derived((data?.tasks ?? []).slice(0, limit));
	const moreTasks = $derived(Math.max(0, (data?.tasks.length ?? 0) - limit));
</script>

{#if signedOut}
	<section class="notice" role="status">
		<h1>This display is not set up</h1>
		<p class="muted">Ask an admin for a new set-up link in Settings, under Hub displays.</p>
	</section>
{:else if !data}
	<p class="muted" role="status">{error || 'Loading…'}</p>
{:else}
	<div class="hub">
		<h1 class="fa-visually-hidden">{data.household.name}: today</h1>
		<header>
			{#if clock}
				<p class="time" aria-label="Time">{clock.time}</p>
				<p class="date">{clock.date}</p>
			{/if}
			<p class="home muted">{data.household.name}</p>
		</header>

		<section aria-labelledby="hub-tasks">
			<h2 id="hub-tasks">Today</h2>
			{#if shownTasks.length === 0}
				<p class="muted">Nothing due today.</p>
			{:else}
				<ul class="tasks">
					{#each shownTasks as t, i (i)}
						<li class="sev-{t.severity}">
							<span class="title">{t.title}</span>
							<span class="who muted">
								{#if t.severity !== 'info'}<strong class="sev">{severityLabel(t.severity as Severity)}</strong>{/if}
								{t.assignee}
							</span>
						</li>
					{/each}
				</ul>
				{#if moreTasks > 0}<p class="muted">and {moreTasks} more</p>{/if}
			{/if}
		</section>

		{#if data.cards.length > 0}
			<section class="cards" aria-label="Summaries">
				{#each data.cards as c (c.plugin + c.subject)}
					<SummaryCard
						card={c.card}
						label={`${c.name}, ${c.subject_name}`}
						title={`${c.name} · ${c.subject_name}`}
					/>
				{/each}
			</section>
		{/if}

		{#if error}<p class="stale muted" role="status">May be out of date: {error}</p>{/if}
	</div>
{/if}

<style>
	.hub {
		display: grid;
		gap: calc(var(--fa-space) * 3);
	}

	header {
		display: grid;
		gap: 0;
	}

	p {
		margin: 0;
	}

	.time {
		font-size: 4rem;
		font-weight: 700;
		line-height: 1.1;
	}

	.date {
		font-size: 1.75rem;
	}

	h2 {
		margin: 0 0 var(--fa-space);
	}

	.tasks {
		list-style: none;
		margin: 0;
		padding: 0;
		display: grid;
		gap: var(--fa-space);
		font-size: 1.5rem;
	}

	.tasks li {
		display: flex;
		justify-content: space-between;
		gap: calc(var(--fa-space) * 2);
		padding: var(--fa-space) calc(var(--fa-space) * 2);
		background: var(--fa-surface);
		border-radius: var(--fa-radius);
		border-left: calc(var(--fa-space) * 0.5) solid var(--fa-border);
	}

	.tasks li.sev-action_needed {
		border-left-color: var(--fa-attention);
	}

	.tasks li.sev-urgent {
		border-left-color: var(--fa-urgent);
	}

	.sev {
		color: var(--fa-text);
		margin-right: var(--fa-space);
	}

	.cards {
		display: grid;
		grid-template-columns: repeat(auto-fit, minmax(min(18rem, 100%), 1fr));
		gap: calc(var(--fa-space) * 2);
		font-size: 1.25rem;
	}

	.notice {
		margin-top: 20vh;
		text-align: center;
	}
</style>
