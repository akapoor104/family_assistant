<!--
	The Home "Today" list: requests to answer, tasks waiting for my approval,
	and what is due today or overdue. Only as many items as the mode's
	`itemsPerScreen` token; the rest are behind "Show all" (the Tasks screen has
	them all). A signed-out visitor sees nothing here (Home shows the sign-in links).
-->
<script lang="ts">
	import { ApiError, explain } from '#lib/api.ts';
	import { mode } from '#lib/mode.svelte.ts';
	import { getToday, todayIso, type Task, type Today } from '#lib/tasks.ts';
	import TaskItem from './TaskItem.svelte';

	let data = $state<Today | null>(null);
	let error = $state('');
	let hidden = $state(false);
	let showAll = $state(false);

	async function load() {
		try {
			data = await getToday();
			error = '';
		} catch (e) {
			hidden = e instanceof ApiError && e.status === 401;
			error = explain(e);
		}
	}

	$effect(() => {
		void load();
	});

	const simple = $derived(mode.tokens.wording === 'simple');
	const limit = $derived(showAll ? Infinity : mode.tokens.itemsPerScreen);
	const today = todayIso();

	const progress = $derived.by(() => {
		if (!data || data.done_today === 0) return '';
		const n = data.done_today;
		const streak = data.streak_days > 1 ? `, ${data.streak_days} days in a row` : '';
		return simple ? `You finished ${n} today${streak}. Well done!` : `${n} done today${streak}`;
	});

	const total = $derived(data ? data.requests.length + data.approvals.length + data.today.length : 0);
	const shownTotal = $derived(Math.min(total, limit === Infinity ? total : limit));

	/** The first `limit` items across the three sections, in order. */
	function take(list: Task[], before: number): Task[] {
		return limit === Infinity ? list : list.slice(0, Math.max(0, limit - before));
	}
	const requests = $derived(data ? take(data.requests, 0) : []);
	const approvals = $derived(data ? take(data.approvals, requests.length) : []);
	const due = $derived(data ? take(data.today, requests.length + approvals.length) : []);
</script>

{#if !hidden}
	<section class="card" aria-labelledby="today-heading">
		<h2 id="today-heading">{simple ? 'To do today' : 'Today'}</h2>
		{#if data === null && !error}
			<p class="muted">Loading…</p>
		{:else if error}
			<p class="muted">{error}</p>
		{:else if data}
			{#if progress}
				<p class="progress">{progress}</p>
			{/if}
			{#if total === 0}
				<p class="muted">{simple ? 'All done for today!' : 'Nothing due today.'}</p>
			{/if}
			{#if requests.length > 0}
				<h3>{simple ? 'Can you help?' : 'Requests'}</h3>
				<ul>
					{#each requests as t (t.id)}
						<TaskItem task={t} onchange={load} {today} />
					{/each}
				</ul>
			{/if}
			{#if approvals.length > 0}
				<h3>{simple ? 'Please check' : 'Waiting for your approval'}</h3>
				<ul>
					{#each approvals as t (t.id)}
						<TaskItem task={t} onchange={load} {today} />
					{/each}
				</ul>
			{/if}
			{#if due.length > 0}
				<h3>{simple ? 'Your list' : 'Due today and overdue'}</h3>
				<ul>
					{#each due as t (t.id)}
						<TaskItem task={t} onchange={load} {today} />
					{/each}
				</ul>
			{/if}
			{#if shownTotal < total}
				<button type="button" class="btn" onclick={() => (showAll = true)}>Show all ({total})</button>
			{/if}
			<p><a href="/tasks">{simple ? 'See my tasks' : 'All tasks'}</a></p>
		{/if}
	</section>
{/if}

<style>
	ul {
		list-style: none;
		padding: 0;
		margin: 0;
	}
	h3 {
		margin: calc(var(--fa-space) * 2) 0 var(--fa-space);
		font-size: 1rem;
	}
	.progress {
		color: var(--fa-ok);
		font-weight: 600;
	}
	.btn {
		min-height: var(--fa-touch);
		padding: 0 calc(var(--fa-space) * 2);
		border-radius: var(--fa-radius);
		border: 1px solid var(--fa-border);
		background: var(--fa-surface);
		color: var(--fa-text);
	}
</style>
