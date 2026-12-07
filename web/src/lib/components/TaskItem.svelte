<!--
	One task with the actions the server says the viewer may take. Wording and
	the number of actions come from design tokens: `wording` (Kid and Senior say
	it simply) and `oneActionPerItem` (Senior offers the main action only, the
	rest behind "More"). Read-only displays draw no buttons.
-->
<script lang="ts">
	import { explain } from '#lib/api.ts';
	import { mode } from '#lib/mode.svelte.ts';
	import { actOnTask, deleteTask, dueLabel, todayIso, type Task, type TaskAction } from '#lib/tasks.ts';

	interface Props {
		task: Task;
		/** Called after the server changed the task, so the list can reload. */
		onchange: () => void;
		/** Today's date, for "Overdue"; defaults to the browser's. */
		today?: string;
	}

	let { task, onchange, today = todayIso() }: Props = $props();

	let busy = $state(false);
	let error = $state('');
	let more = $state(false);

	const simple = $derived(mode.tokens.wording === 'simple');

	interface Choice {
		label: string;
		run: () => Promise<unknown>;
		style: 'primary' | 'secondary';
	}

	const act = (action: TaskAction) => () => actOnTask(task.id, action);

	/** The actions, main one first. */
	const choices = $derived.by(() => {
		const out: Choice[] = [];
		if (task.can_answer) {
			out.push({ label: simple ? 'Yes, I will' : 'Accept', run: act('accept'), style: 'primary' });
			out.push({ label: simple ? 'No thanks' : 'Decline', run: act('decline'), style: 'secondary' });
		}
		if (task.can_approve) {
			out.push({ label: simple ? 'Looks good' : 'Approve', run: act('approve'), style: 'primary' });
			out.push({ label: simple ? 'Try again' : 'Send back', run: act('send-back'), style: 'secondary' });
		}
		if (task.can_complete) {
			out.push({ label: simple ? 'Done!' : 'Mark done', run: act('complete'), style: 'primary' });
		}
		if (task.can_edit) {
			out.push({
				label: simple ? 'Remove' : 'Delete',
				run: () => deleteTask(task.id),
				style: 'secondary'
			});
		}
		return out;
	});

	const shown = $derived(mode.tokens.oneActionPerItem && !more ? choices.slice(0, 1) : choices);
	const hidden = $derived(choices.length - shown.length);

	async function go(choice: Choice) {
		busy = true;
		error = '';
		try {
			await choice.run();
			onchange();
		} catch (e) {
			error = explain(e);
		} finally {
			busy = false;
		}
	}

	const status = $derived.by(() => {
		switch (task.state) {
			case 'requested':
				return task.requester
					? `${task.requester.name} asks you to do this`
					: 'Waiting for you to say yes or no';
			case 'awaiting_approval':
				return task.approver
					? simple
						? `Waiting for ${task.approver.name} to check`
						: `Waiting for ${task.approver.name} to approve`
					: 'Waiting for approval';
			case 'declined':
				return 'Declined';
			case 'done':
				return simple ? 'All done' : 'Done';
			default:
				return '';
		}
	});

	const when = $derived(task.state === 'open' ? dueLabel(task.due, today) : '');
</script>

<li class="task" data-state={task.state}>
	<div class="what">
		<span class="title">{task.title}</span>
		{#if !task.mine}
			<span class="muted">for {task.assignee.name}</span>
		{/if}
		{#if when}
			<span class="when" class:late={when === 'Overdue'}>{when}</span>
		{/if}
		{#if status}
			<span class="muted">{status}</span>
		{/if}
	</div>
	{#if !mode.tokens.readOnly && choices.length > 0}
		<div class="actions">
			{#each shown as choice (choice.label)}
				<button
					type="button"
					class="btn {choice.style}"
					disabled={busy}
					aria-busy={busy}
					onclick={() => go(choice)}
					aria-label="{choice.label}: {task.title}"
				>
					{choice.label}
				</button>
			{/each}
			{#if hidden > 0}
				<button type="button" class="btn secondary" onclick={() => (more = true)}>More</button>
			{/if}
		</div>
	{/if}
	{#if error}
		<p class="error" role="alert">{error}</p>
	{/if}
</li>

<style>
	.task {
		display: flex;
		flex-wrap: wrap;
		align-items: center;
		justify-content: space-between;
		gap: var(--fa-space);
		padding: var(--fa-space) 0;
		border-bottom: 1px solid var(--fa-border);
	}
	.what {
		display: flex;
		flex-wrap: wrap;
		align-items: baseline;
		gap: var(--fa-space);
	}
	.title {
		font-weight: 600;
	}
	.when {
		color: var(--fa-attention);
	}
	.when.late {
		color: var(--fa-urgent);
		font-weight: 600;
	}
	.actions {
		display: flex;
		flex-wrap: wrap;
		gap: var(--fa-space);
	}
	.btn {
		min-height: var(--fa-touch);
		min-width: var(--fa-touch);
		padding: 0 calc(var(--fa-space) * 2);
		border-radius: var(--fa-radius);
		border: 1px solid var(--fa-border);
		cursor: pointer;
	}
	.btn.primary {
		background: var(--fa-accent);
		color: var(--fa-on-accent);
		border-color: var(--fa-accent);
	}
	.btn.secondary {
		background: var(--fa-surface);
		color: var(--fa-text);
	}
	.error {
		flex-basis: 100%;
		margin: 0;
		color: var(--fa-urgent);
	}
</style>
