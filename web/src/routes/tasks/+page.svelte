<script lang="ts">
	import { explain, getMe, type Me } from '#lib/api.ts';
	import TaskItem from '#lib/components/TaskItem.svelte';
	import { mode } from '#lib/mode.svelte.ts';
	import {
		createTask,
		listTasks,
		todayIso,
		type Filter,
		type NewTask,
		type Scope,
		type Task
	} from '#lib/tasks.ts';

	let me = $state<Me | null>(null);
	let tasks = $state<Task[] | null>(null);
	let error = $state('');
	let filter: Filter = $state('today');
	let scope: Scope = $state('mine');

	// Add form
	let title = $state('');
	let due = $state('');
	let assignee = $state('');
	let askToCheck = $state(false);
	let isPrivate = $state(false);
	let saving = $state(false);
	let formError = $state('');
	/** Said aloud by screen readers after a task is added. */
	let added = $state('');

	const simple = $derived(mode.tokens.wording === 'simple');
	const children = $derived(me?.children ?? []);
	const today = todayIso();

	async function load() {
		try {
			tasks = await listTasks(filter, scope);
			error = '';
		} catch (e) {
			tasks = [];
			error = explain(e);
		}
	}

	$effect(() => {
		getMe()
			.then((m) => (me = m))
			.catch(() => {});
	});

	$effect(() => {
		// Reload when the tab or scope changes.
		void filter;
		void scope;
		void load();
	});

	const tabs: { id: Filter; label: string; simpleLabel: string }[] = [
		{ id: 'today', label: 'Today', simpleLabel: 'Today' },
		{ id: 'upcoming', label: 'Upcoming', simpleLabel: 'Coming up' },
		{ id: 'requests', label: 'Requests', simpleLabel: 'Asks' },
		{ id: 'done', label: 'Done', simpleLabel: 'Finished' }
	];

	async function add(event: SubmitEvent) {
		event.preventDefault();
		if (!title.trim()) return;
		saving = true;
		formError = '';
		added = '';
		const body: NewTask = { title: title.trim() };
		if (due) body.due = due;
		if (assignee) body.assignee = assignee;
		if (askToCheck && me) body.approver = me.member.id;
		if (isPrivate) body.data_class = 'sensitive';
		try {
			await createTask(body);
			added = simple ? 'Added.' : 'Task added.';
			title = '';
			due = '';
			askToCheck = false;
			await load();
		} catch (e) {
			formError = explain(e);
		} finally {
			saving = false;
		}
	}

	const limit = $derived(mode.tokens.itemsPerScreen);
	let showAll = $state(false);
	const shown = $derived(tasks && !showAll ? tasks.slice(0, limit) : (tasks ?? []));
</script>

<svelte:head>
	<title>Tasks · Family Assistant</title>
</svelte:head>

<h1>{simple ? 'My tasks' : 'Tasks'}</h1>

{#if !mode.tokens.readOnly}
	<form class="card add" onsubmit={add} aria-labelledby="add-heading">
		<h2 id="add-heading">{simple ? 'Add a task' : 'New task'}</h2>
		<label>
			{simple ? 'What needs doing?' : 'Title'}
			<input
				type="text"
				bind:value={title}
				maxlength="200"
				required
				aria-invalid={formError ? 'true' : undefined}
				aria-describedby={formError ? 'task-form-error' : undefined}
			/>
		</label>
		<label>
			{simple ? 'By when?' : 'Due date'}
			<input type="date" bind:value={due} />
		</label>
		{#if children.length > 0}
			<label>
				{simple ? 'Who is it for?' : 'For'}
				<select bind:value={assignee}>
					<option value="">Me</option>
					{#each children as c (c.id)}
						<option value={c.id}>{c.name}</option>
					{/each}
				</select>
			</label>
			{#if assignee}
				<label class="check">
					<input type="checkbox" bind:checked={askToCheck} />
					{simple ? 'I will check it when it is done' : 'I approve it when it is done'}
				</label>
			{/if}
		{/if}
		<label class="check">
			<input type="checkbox" bind:checked={isPrivate} />
			{simple ? 'Keep the words private' : 'Private (health or money): outside notifications use a generic title'}
		</label>
		<button type="submit" class="btn primary" disabled={saving || !title.trim()}>
			{simple ? 'Add' : 'Add task'}
		</button>
		{#if formError}
			<p class="error" id="task-form-error" role="alert">{formError}</p>
		{/if}
	</form>
{/if}

<p class="fa-visually-hidden" role="status">{added}</p>

<section class="card" aria-label="Task list">
	<div class="tabs" role="group" aria-label="Show">
		{#each tabs as tab (tab.id)}
			<button
				type="button"
				class="tab"
				aria-pressed={filter === tab.id}
				onclick={() => {
					filter = tab.id;
					showAll = false;
				}}
			>
				{simple ? tab.simpleLabel : tab.label}
			</button>
		{/each}
	</div>
	{#if children.length > 0}
		<div class="tabs" role="group" aria-label="Whose tasks">
			<button type="button" class="tab" aria-pressed={scope === 'mine'} onclick={() => (scope = 'mine')}>
				Mine
			</button>
			<button
				type="button"
				class="tab"
				aria-pressed={scope === 'children'}
				onclick={() => (scope = 'children')}
			>
				{simple ? 'My children' : 'Children'}
			</button>
			<button
				type="button"
				class="tab"
				aria-pressed={scope === 'created'}
				onclick={() => (scope = 'created')}
			>
				{simple ? 'I asked for' : 'Made by me'}
			</button>
		</div>
	{/if}

	{#if tasks === null}
		<p class="muted" role="status">Loading…</p>
	{:else if error}
		<p class="muted" role="alert">{error}</p>
	{:else if tasks.length === 0}
		<p class="muted">{simple ? 'Nothing here.' : 'No tasks in this list.'}</p>
	{:else}
		<ul>
			{#each shown as t (t.id)}
				<TaskItem task={t} onchange={load} {today} />
			{/each}
		</ul>
		{#if shown.length < tasks.length}
			<button type="button" class="btn" onclick={() => (showAll = true)}>
				Show all ({tasks.length})
			</button>
		{/if}
	{/if}
</section>

<style>
	.add {
		display: grid;
		gap: var(--fa-space);
		margin-bottom: calc(var(--fa-space) * 2);
	}
	label {
		display: grid;
		gap: calc(var(--fa-space) / 2);
	}
	label.check {
		display: flex;
		align-items: center;
		gap: var(--fa-space);
	}
	label.check input {
		min-height: auto;
		width: 1.25rem;
		height: 1.25rem;
	}
	.tabs {
		display: flex;
		flex-wrap: wrap;
		gap: var(--fa-space);
		margin-bottom: var(--fa-space);
	}
	.tab,
	.btn {
		min-height: var(--fa-touch);
		min-width: var(--fa-touch);
		padding: 0 calc(var(--fa-space) * 2);
		border-radius: var(--fa-radius);
		border: 1px solid var(--fa-border);
		background: var(--fa-surface);
		color: var(--fa-text);
	}
	.tab[aria-pressed='true'],
	.btn.primary {
		background: var(--fa-accent);
		color: var(--fa-on-accent);
		border-color: var(--fa-accent);
	}
	ul {
		list-style: none;
		padding: 0;
		margin: 0;
	}
	.error {
		margin: 0;
		color: var(--fa-urgent);
	}
</style>
