<!--
	The System screen (admins only): plugin health, events that could not be
	delivered, backup, disk and database, and the parts that arrive with M4.
	The server answers 404 to anyone else, and this shows a plain "not
	available" then. Refreshes when a plugin is paused or resumed.
-->
<script lang="ts">
	import { ApiError, explain, getJson, postJson } from '#lib/api.ts';
	import { bytes } from '#lib/format.ts';
	import DriveBackup from './DriveBackup.svelte';

	interface SystemPlugin {
		id: string;
		name: string;
		state: 'active' | 'pending_approval' | 'suspended' | 'none';
		live_version: string | null;
		failures_recent: number;
		can_roll_back: boolean;
		suspended_at?: string;
		last_error?: string;
	}
	interface Summary {
		now: string;
		suspension_rule: { failures: number; window_minutes: number };
		plugins: SystemPlugin[];
		bus: { queued: number; dead_letters: number };
		backup: { state: 'unknown' | 'none_found' | 'ok'; last_at?: string; size_bytes?: number };
		drive_backup: {
			state: 'not_connected' | 'waiting' | 'ok' | 'failed';
			last_ok_at: string | null;
			last_failure_at: string | null;
			failure: string | null;
		};
		disk: { free_bytes: number | null; total_bytes: number | null };
		database: { size_bytes: number | null };
		ai_spend: {
			state: string;
			reason?: string | null;
			summary?: string;
			pricing?: string;
		};
		local_model: { state: string };
		speech: { state: string; model?: string | null };
	}
	interface DeadLetter {
		event: string;
		topic: string;
		plugin: string;
		owner_kind: 'member' | 'household' | 'unknown';
		died_at: string;
		attempts: number;
		error: string;
	}

	let summary: Summary | null = $state(null);
	let dead: DeadLetter[] = $state([]);
	let unavailable = $state(false);
	let error = $state('');
	let busy = $state(false);

	const STATE_WORDS: Record<string, string> = {
		active: 'Running',
		pending_approval: 'Waiting for approval',
		suspended: 'Paused by the system',
		none: 'Not live'
	};
	const NOT_CONFIGURED = 'Not set up yet';
	const AI_REASONS: Record<string, string> = {
		pricing_unreviewed: 'the price list has not been reviewed yet',
		no_price: 'a model in use has no price in the price list',
		monthly_cap: 'this month’s budget is used up'
	};

	async function load() {
		try {
			summary = await getJson<Summary>('/api/admin/system');
			dead = (await getJson<{ dead_letters: DeadLetter[] }>('/api/admin/dead-letters')).dead_letters;
			error = '';
		} catch (e) {
			if (e instanceof ApiError && (e.status === 404 || e.status === 401)) unavailable = true;
			else error = explain(e);
		}
	}

	$effect(() => {
		load();
	});

	$effect(() => {
		if (typeof EventSource === 'undefined') return;
		const source = new EventSource('/api/stream');
		const reload = () => {
			if (!busy) load();
		};
		source.addEventListener('plugin_state', reload);
		source.addEventListener('plugin', reload);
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

	const enc = encodeURIComponent;
	const resume = (p: SystemPlugin) => run(() => postJson(`/api/admin/plugins/${enc(p.id)}/resume`));
	const retry = (d: DeadLetter) =>
		run(() => postJson(`/api/admin/dead-letters/${enc(d.event)}/${enc(d.plugin)}/retry`));
	const discard = (d: DeadLetter) =>
		run(() => postJson(`/api/admin/dead-letters/${enc(d.event)}/${enc(d.plugin)}/discard`));

	const when = (iso: string) => new Date(iso).toLocaleString();
</script>

{#if unavailable}
	<p class="muted">This is not available.</p>
{:else}
	{#if error}<p class="error" role="alert">{error}</p>{/if}
	{#if summary === null}
		{#if !error}<p class="muted">Loading…</p>{/if}
	{:else}
		<div class="stack">
			<section class="card" aria-labelledby="sys-plugins">
				<h2 id="sys-plugins">Plugins</h2>
				<p class="muted">
					A plugin that fails {summary.suspension_rule.failures} times in {summary.suspension_rule
						.window_minutes} minutes is paused for everyone until an admin resumes it.
				</p>
				{#each summary.plugins as p (p.id)}
					<article class:paused={p.state === 'suspended'}>
						<h3>
							{p.name}
							<span class="muted">{p.live_version ?? ''} · {STATE_WORDS[p.state] ?? p.state}</span>
						</h3>
						<p class="muted">
							{p.failures_recent} recent failure{p.failures_recent === 1 ? '' : 's'}
							{#if p.suspended_at}· paused {when(p.suspended_at)}{/if}
						</p>
						{#if p.state === 'suspended'}
							{#if p.last_error}<p class="muted">Last error: {p.last_error}</p>{/if}
							<button type="button" disabled={busy} onclick={() => resume(p)}>Resume {p.name}</button>
							{#if p.can_roll_back}
								<a href="/settings">Roll back to the previous version in Settings</a>
							{/if}
						{/if}
					</article>
				{:else}
					<p class="muted">No plugins are installed.</p>
				{/each}
			</section>

			<section class="card" aria-labelledby="sys-events">
				<h2 id="sys-events">Events</h2>
				<p>
					{summary.bus.queued} waiting to be delivered · {summary.bus.dead_letters} could not be
					delivered
				</p>
				{#if dead.length > 0}
					<ul class="dead">
						{#each dead as d (d.event + d.plugin)}
							<li>
								<strong>{d.topic}</strong> for {d.plugin}
								<span class="muted">
									({d.owner_kind}, {d.attempts} attempt{d.attempts === 1 ? '' : 's'}, {when(d.died_at)})
								</span>
								<span class="muted">{d.error}</span>
								<button type="button" disabled={busy} onclick={() => retry(d)}>
									Retry {d.topic}
								</button>
								<button type="button" disabled={busy} onclick={() => discard(d)}>
									Discard {d.topic}
								</button>
							</li>
						{/each}
					</ul>
				{/if}
			</section>

			<section class="card" aria-labelledby="sys-backup">
				<h2 id="sys-backup">Backup</h2>
				{#if summary.backup.state === 'ok' && summary.backup.last_at}
					<p>Last backup {when(summary.backup.last_at)}, {bytes(summary.backup.size_bytes)}</p>
				{:else if summary.backup.state === 'none_found'}
					<p>No backup found in the backup folder.</p>
				{:else}
					<p class="muted">Unknown: the server does not know where backups are kept.</p>
				{/if}
				{#if summary.drive_backup.state === 'ok' && summary.drive_backup.last_ok_at}
					<p>Last copy to Google Drive {when(summary.drive_backup.last_ok_at)}</p>
				{:else if summary.drive_backup.state === 'failed'}
					<p role="alert">The last copy to Google Drive failed.</p>
				{/if}
			</section>

			<DriveBackup />

			<section class="card" aria-labelledby="sys-storage">
				<h2 id="sys-storage">Storage</h2>
				<p>Disk space free: {bytes(summary.disk.free_bytes)}</p>
				<p>Database size: {bytes(summary.database.size_bytes)}</p>
			</section>

			<section class="card" aria-labelledby="sys-ai">
				<h2 id="sys-ai">AI and speech</h2>
				<p>
					AI spend:
					{#if summary.ai_spend.state === 'not_configured'}
						<span class="muted">{NOT_CONFIGURED}</span>
					{:else if summary.ai_spend.state === 'unavailable'}
						<span role="status">
							online AI is off:
							{AI_REASONS[summary.ai_spend.reason ?? ''] ?? summary.ai_spend.reason}
						</span>
						<a href="/settings/budget">AI budget</a>
					{:else}
						{summary.ai_spend.summary} this month
						{#if summary.ai_spend.state === 'warning'}<span role="status">(nearly used up)</span>{/if}
						<a href="/settings/budget">AI budget</a>
					{/if}
				</p>
				<p>Local language model: <span class="muted">{NOT_CONFIGURED}</span></p>
				<p>
					Speech recognition:
					{#if summary.speech.state === 'ok'}
						<span>working</span>
					{:else if summary.speech.state === 'unreachable'}
						<span role="status">not answering, so the voice button is hidden</span>
					{:else}
						<span class="muted">{NOT_CONFIGURED}</span>
					{/if}
				</p>
			</section>
		</div>
	{/if}
{/if}

<style>
	.stack {
		display: grid;
		gap: calc(var(--fa-space) * 2);
	}
	article + article {
		margin-top: calc(var(--fa-space) * 2);
	}
	h3 {
		margin: 0;
	}
	.paused {
		border-left: calc(var(--fa-space) / 2) solid var(--fa-urgent);
		padding-left: var(--fa-space);
	}
	.error {
		color: var(--fa-urgent);
	}
	.dead {
		padding: 0;
		list-style: none;
		display: grid;
		gap: var(--fa-space);
	}
	button {
		margin-right: var(--fa-space);
	}
</style>
