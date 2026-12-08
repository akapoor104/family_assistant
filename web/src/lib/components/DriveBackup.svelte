<!--
	System screen card (admins): also copy each backup to Google Drive (WP-3.4).
	The copy is the same encrypted file as on the server's disk, put in a
	folder this app creates; the app can see only files it made itself.
	Nothing is asked of Google until the button is pressed. Shows nothing for
	anyone but an admin, or when the family has not set up Google.
-->
<script lang="ts">
	import { deleteJson, explain, getJson, postJson } from '#lib/api.ts';

	interface DriveStatus {
		connected: boolean;
		mine: boolean;
		broken: boolean;
		last_ok_at: string | null;
		last_failure_at: string | null;
		failure: 'not_connected' | 'grant_broken' | 'unreachable' | 'upload_failed' | null;
	}
	interface Status {
		available: boolean;
		can_connect: boolean;
		drive?: DriveStatus;
	}

	let {
		search = typeof window === 'undefined' ? '' : window.location.search,
		go = (url: string) => window.location.assign(url)
	}: { search?: string; go?: (url: string) => void } = $props();

	let status = $state<Status | null>(null);
	let busy = $state(false);
	let message = $state('');
	let error = $state('');

	const when = (iso: string) => new Date(iso).toLocaleString();

	function fromReturn(params: URLSearchParams): string {
		if (params.get('drive') === 'connected')
			return 'Connected. The next backup will also be copied to Google Drive.';
		switch (params.get('drive_error')) {
			case null:
				return '';
			case 'cancelled':
				return 'Nothing was connected.';
			case 'expired':
				return 'That took too long, or you were signed in as someone else. Please try again.';
			default:
				return 'Google Drive could not be connected. Please try again.';
		}
	}

	const FAILURES: Record<string, string> = {
		not_connected: 'The last copy failed: Google Drive is not connected.',
		grant_broken: 'The last copy failed: Google no longer accepts the connection. Connect it again.',
		unreachable: 'The last copy failed: Google could not be reached. It will be tried again.',
		upload_failed: 'The last copy failed. The backup on this server is safe. It will be tried again.'
	};

	async function load() {
		try {
			status = await getJson<Status>('/api/google');
		} catch {
			status = null;
		}
	}

	$effect(() => {
		message = fromReturn(new URLSearchParams(search));
		load();
	});

	async function connect() {
		busy = true;
		error = '';
		try {
			const { url } = await postJson<{ url: string }>('/api/google/connect', {
				features: ['drive']
			});
			go(url);
		} catch (e) {
			error = explain(e);
			busy = false;
		}
	}

	async function disconnect() {
		busy = true;
		error = '';
		message = '';
		try {
			await deleteJson('/api/google/drive');
			message = 'Turned off. Backups already in your Drive stay there until you delete them.';
			await load();
		} catch (e) {
			error = explain(e);
		}
		busy = false;
	}
</script>

{#if status?.available && status.drive}
	{@const d = status.drive}
	<section class="card" aria-labelledby="sys-drive">
		<h2 id="sys-drive">Backup to Google Drive</h2>
		<p>
			Each backup is also copied to a folder called "Family Assistant backups" in your Google
			Drive. The copy is already locked with the backup key, so Google cannot read it, and this
			app can see only the files it put there.
		</p>
		<p class="muted">
			Copying also needs <code>FA_BACKUP_DRIVE=true</code> in <code>deploy/.env</code>
			(see <code>deploy/README.md</code>).
		</p>
		{#if !d.connected}
			<p>Not connected.</p>
		{:else if d.broken}
			<p role="status">Google no longer accepts the connection.</p>
		{:else if d.mine}
			<p>Connected.</p>
		{:else}
			<p>Connected by another admin.</p>
		{/if}
		{#if d.last_ok_at}
			<p>Last copy to Google Drive: {when(d.last_ok_at)}</p>
		{:else if d.connected}
			<p class="muted">No backup has been copied yet.</p>
		{/if}
		{#if d.failure}
			<p role="alert">{FAILURES[d.failure]}</p>
		{/if}
		{#if !status.can_connect}
			<p>
				<a href="/auth/google/start">Sign in with Google</a> to change this.
			</p>
		{:else if d.connected && !d.mine}
			<p class="muted">Only the admin who connected it can turn it off.</p>
		{:else if d.connected && d.broken}
			<button type="button" disabled={busy} onclick={connect}>Connect Google Drive again</button>
			<button type="button" disabled={busy} onclick={disconnect}>Turn off Google Drive backup</button>
		{:else if d.connected}
			<button type="button" disabled={busy} onclick={disconnect}>Turn off Google Drive backup</button>
		{:else}
			<button type="button" disabled={busy} onclick={connect}>Connect Google Drive</button>
		{/if}
		{#if message}<p role="status">{message}</p>{/if}
		{#if error}<p role="alert">{error}</p>{/if}
	</section>
{/if}
