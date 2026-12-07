<!--
	Installed plugins for admins: approve a version that asks for new
	permissions, and roll back to the previous version after a preview.
	Shows nothing to members who are not admins.
-->
<script lang="ts">
	import { ApiError, explain, getJson, postJson } from '#lib/api.ts';

	interface Version {
		version: string;
		state: string;
		contract: string;
		installed_at: string;
		new_permissions?: string[];
		error?: string;
	}
	interface AdminPlugin {
		id: string;
		name: string;
		live_version: string | null;
		state: string;
		versions: Version[];
	}
	interface Preview {
		plugin: string;
		from: string;
		to: string;
		records_lost: number;
	}

	let plugins: AdminPlugin[] | null = $state(null);
	let hidden = $state(false);
	let error = $state('');
	let preview: Preview | null = $state(null);
	let busy = $state(false);

	const STATE_WORDS: Record<string, string> = {
		active: 'Live',
		pending_approval: 'Waiting for approval',
		ready: 'Ready',
		previous: 'Kept for rollback',
		failed: 'Refused',
		retired: 'Retired',
		none: 'Not live'
	};

	async function load() {
		try {
			plugins = (await getJson<{ plugins: AdminPlugin[] }>('/api/admin/plugins')).plugins;
		} catch (e) {
			if (e instanceof ApiError && (e.code === 'not_admin' || e.status === 401)) hidden = true;
			else error = explain(e);
		}
	}

	$effect(() => {
		load();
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

	function approve(p: AdminPlugin, v: Version) {
		return run(() =>
			postJson(`/api/admin/plugins/${encodeURIComponent(p.id)}/versions/${encodeURIComponent(v.version)}/approve`)
		);
	}

	function askRollback(p: AdminPlugin) {
		return run(async () => {
			preview = await getJson<Preview>(`/api/admin/plugins/${encodeURIComponent(p.id)}/rollback`);
		});
	}

	function rollback(p: Preview) {
		return run(async () => {
			await postJson(`/api/admin/plugins/${encodeURIComponent(p.plugin)}/rollback`);
			preview = null;
		});
	}

	const hasPrevious = (p: AdminPlugin) => p.versions.some((v) => v.state === 'previous');
</script>

{#if !hidden}
	<section class="card" aria-labelledby="plugins-heading">
		<h2 id="plugins-heading">Plugins</h2>
		{#if error}<p class="error" role="alert">{error}</p>{/if}
		{#if plugins === null}
			{#if !error}<p class="muted">Loading…</p>{/if}
		{:else if plugins.length === 0}
			<p class="muted">No plugins are installed. Use <code>fa-cli plugin install</code>.</p>
		{:else}
			{#each plugins as p (p.id)}
				<article>
					<h3>{p.name} <span class="muted">{p.live_version ?? ''} · {STATE_WORDS[p.state] ?? p.state}</span></h3>
					<ul>
						{#each p.versions as v (v.version)}
							<li>
								{v.version}: {STATE_WORDS[v.state] ?? v.state}
								{#if v.error}<span class="muted">({v.error})</span>{/if}
								{#if v.state === 'pending_approval'}
									{#if v.new_permissions?.length}
										<span class="muted">asks for {v.new_permissions.join(', ')}</span>
									{/if}
									<button type="button" disabled={busy} onclick={() => approve(p, v)}>
										Approve {v.version}
									</button>
								{/if}
							</li>
						{/each}
					</ul>
					{#if hasPrevious(p) && preview?.plugin !== p.id}
						<button type="button" disabled={busy} onclick={() => askRollback(p)}>Roll back…</button>
					{/if}
					{#if preview && preview.plugin === p.id}
						<div class="confirm" role="group" aria-label="Confirm rollback">
							<p>
								Roll back {p.name} from {preview.from} to {preview.to}?
								{#if preview.records_lost > 0}
									{preview.records_lost} record{preview.records_lost === 1 ? '' : 's'} saved since the upgrade will be lost.
								{:else}
									No records will be lost.
								{/if}
							</p>
							<button type="button" disabled={busy} onclick={() => rollback(preview!)}>Roll back to {preview.to}</button>
							<button type="button" disabled={busy} onclick={() => (preview = null)}>Cancel</button>
						</div>
					{/if}
				</article>
			{/each}
		{/if}
	</section>
{/if}

<style>
	article + article {
		margin-top: calc(var(--fa-space) * 2);
	}
	h3 {
		margin: 0;
	}
	.error {
		color: var(--fa-urgent);
	}
	button {
		margin-left: var(--fa-space);
	}
	.confirm {
		margin-top: var(--fa-space);
	}
</style>
