<!--
	Export and delete one member's data (admins only, WP-6.4). Both need a
	Google sign-in within the last 15 minutes; the server decides, this only
	explains. Deleting asks for the member's name and says plainly that
	backups still hold the data until they expire.
-->
<script lang="ts">
	import { ApiError, explain, postDownload, postJson } from '#lib/api.ts';
	import { dialog } from '#lib/focus.ts';
	import type { Member } from '#lib/people.ts';

	let { member, ondeleted }: { member: Member; ondeleted: () => void } = $props();

	let busy = $state(false);
	let error = $state('');
	let needSignIn = $state(false);
	let notice = $state('');
	let confirming = $state(false);
	let typed = $state('');

	const matches = $derived(typed.trim() === member.name);

	function problem(e: unknown): string {
		needSignIn = e instanceof ApiError && e.code === 'recent_sign_in_required';
		if (e instanceof ApiError && e.code === 'name_mismatch') {
			return 'The name did not match. Nothing was deleted.';
		}
		if (e instanceof ApiError && e.code === 'last_admin') {
			return 'There must always be at least one admin. Make someone else an admin first. Nothing was deleted.';
		}
		return explain(e);
	}

	async function exportData() {
		busy = true;
		error = '';
		notice = '';
		needSignIn = false;
		try {
			const { blob, filename } = await postDownload(
				`/api/members/${encodeURIComponent(member.id)}/export`
			);
			const url = URL.createObjectURL(blob);
			const link = document.createElement('a');
			link.href = url;
			link.download = filename;
			link.click();
			URL.revokeObjectURL(url);
			notice = `Saved ${filename}. It is not encrypted and holds ${member.name}’s sensitive data: keep it private and delete it when you are done.`;
		} catch (e) {
			error = problem(e);
		} finally {
			busy = false;
		}
	}

	async function remove(event: Event) {
		event.preventDefault();
		if (!matches) return;
		busy = true;
		error = '';
		needSignIn = false;
		try {
			await postJson(`/api/members/${encodeURIComponent(member.id)}/delete`, {
				name: typed.trim()
			});
			confirming = false;
			ondeleted();
		} catch (e) {
			error = problem(e);
		} finally {
			busy = false;
		}
	}

	function cancel() {
		confirming = false;
		typed = '';
		error = '';
	}
</script>

<div class="data">
	<div class="row">
		<button type="button" disabled={busy} onclick={exportData} aria-label={`Export data of ${member.name}`}>
			Export data
		</button>
		<button
			type="button"
			class="danger"
			disabled={busy}
			onclick={() => (confirming = true)}
			aria-haspopup="dialog"
			aria-label={`Delete ${member.name}`}
		>
			Delete
		</button>
	</div>
	{#if notice}<p class="muted" role="status">{notice}</p>{/if}
	{#if error}
		<p class="error" role="alert">
			{error}
			{#if needSignIn}<a href="/auth/google/start">Sign in with Google again</a>{/if}
		</p>
	{/if}

	{#if confirming}
		<div
			class="confirm"
			role="alertdialog"
			aria-modal="true"
			aria-labelledby={`del-${member.id}`}
			tabindex="-1"
			use:dialog={{ onclose: cancel }}
		>
		<form onsubmit={remove}>
			<h4 id={`del-${member.id}`}>Delete {member.name}?</h4>
			<p>
				This permanently deletes {member.name}’s records (health and money included), attachments,
				tasks, notifications, sharing settings, sign-in, devices, and the notes and cheers they
				sent. Household data stays with the household, and the audit log keeps a line saying this
				happened.
			</p>
			<p>
				<strong>Backups still hold this data</strong> until they expire (up to 12 months for monthly
				backups). Deleting does not change them. Consider exporting first.
			</p>
			<label>
				Type {member.name} to confirm
				<input bind:value={typed} autocomplete="off" />
			</label>
			<div class="row">
				<button type="submit" class="danger" disabled={busy || !matches}>
					Delete {member.name} for good
				</button>
				<button type="button" disabled={busy} onclick={cancel}>Cancel</button>
			</div>
		</form>
		</div>
	{/if}
</div>

<style>
	.data,
	.confirm,
	form {
		display: grid;
		gap: var(--fa-space);
		justify-items: start;
	}

	.row {
		display: flex;
		flex-wrap: wrap;
		gap: var(--fa-space);
	}

	.confirm {
		border: 1px solid var(--fa-urgent);
		border-radius: var(--fa-radius);
		padding: calc(var(--fa-space) * 2);
	}

	h4,
	p {
		margin: 0;
	}

	label {
		display: grid;
		gap: calc(var(--fa-space) / 2);
	}

	.error {
		color: var(--fa-urgent);
	}

	.danger {
		color: var(--fa-urgent);
	}

	button,
	input {
		min-height: var(--fa-touch);
		border-radius: var(--fa-radius);
	}
</style>
