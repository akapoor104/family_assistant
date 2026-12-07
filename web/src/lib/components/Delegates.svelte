<!--
	Delegates (adults): let another adult act for you in one plugin, see the
	permissions you gave and received, and withdraw one at any time. Shows
	nothing to children.
-->
<script lang="ts">
	import {
		ApiError,
		deleteJson,
		explain,
		getJson,
		listPlugins,
		postJson,
		type NameRef,
		type PluginInfo
	} from '#lib/api.ts';
	import { wording, type Delegation } from '#lib/people.ts';

	interface Data {
		given: Delegation[];
		received: Delegation[];
		adults: NameRef[];
	}

	let data = $state<Data | null>(null);
	let plugins: PluginInfo[] = $state([]);
	let hidden = $state(false);
	let error = $state('');
	let busy = $state(false);
	let delegate = $state('');
	let plugin = $state('');

	async function load() {
		try {
			data = await getJson<Data>('/api/delegates');
			plugins = await listPlugins().catch(() => []);
		} catch (e) {
			if (e instanceof ApiError && (e.code === 'adults_only' || e.status === 401)) hidden = true;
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

	function grant(event: Event) {
		event.preventDefault();
		return run(async () => {
			await postJson('/api/delegates', { delegate_id: delegate, plugin });
			delegate = '';
			plugin = '';
		});
	}

	const withdraw = (d: Delegation) =>
		run(() => deleteJson(`/api/delegates/${encodeURIComponent(d.id)}`));

	const pluginName = (id: string) => plugins.find((p) => p.id === id)?.name ?? id;
</script>

{#if !hidden}
	<section class="card" aria-labelledby="delegates-heading">
		<h2 id="delegates-heading">{wording('Delegates', 'Helpers')}</h2>
		<p class="muted">
			{wording(
				'A delegate can act for you in one plugin. You can see what they did, and withdraw this at any time.',
				'A helper can do things for you in one app. You can stop it any time.'
			)}
		</p>
		{#if error}<p class="error" role="alert">{error}</p>{/if}

		{#if data === null}
			{#if !error}<p class="muted">Loading…</p>{/if}
		{:else}
			<h3>{wording('You gave', 'Your helpers')}</h3>
			{#if data.given.length === 0}
				<p class="muted">Nobody yet.</p>
			{:else}
				<ul>
					{#each data.given as d (d.id)}
						<li>
							{d.delegate?.name}: {pluginName(d.plugin)}
							<button
								type="button"
								disabled={busy}
								aria-label={`Withdraw ${pluginName(d.plugin)} from ${d.delegate?.name}`}
								onclick={() => withdraw(d)}>Withdraw</button
							>
						</li>
					{/each}
				</ul>
			{/if}

			<h3>{wording('You received', 'You help')}</h3>
			{#if data.received.length === 0}
				<p class="muted">Nobody yet.</p>
			{:else}
				<ul>
					{#each data.received as d (d.id)}
						<li>{d.owner?.name}: {pluginName(d.plugin)}</li>
					{/each}
				</ul>
			{/if}

			<form onsubmit={grant}>
				<h3>{wording('Give a delegate permission', 'Add a helper')}</h3>
				<label>
					Who
					<select bind:value={delegate} required>
						<option value="">Choose…</option>
						{#each data.adults as a (a.id)}
							<option value={a.id}>{a.name}</option>
						{/each}
					</select>
				</label>
				<label>
					Plugin
					<select bind:value={plugin} required>
						<option value="">Choose…</option>
						{#each plugins as p (p.id)}
							<option value={p.id}>{p.name}</option>
						{/each}
					</select>
				</label>
				<button type="submit" disabled={busy || !delegate || !plugin}>Give permission</button>
			</form>
		{/if}
	</section>
{/if}

<style>
	ul {
		list-style: none;
		margin: 0 0 var(--fa-space);
		padding: 0;
		display: grid;
		gap: var(--fa-space);
	}

	li {
		display: flex;
		flex-wrap: wrap;
		align-items: center;
		gap: var(--fa-space);
	}

	form {
		display: grid;
		gap: var(--fa-space);
		justify-items: start;
	}

	h3 {
		margin: var(--fa-space) 0 0;
	}

	label {
		display: grid;
		gap: calc(var(--fa-space) / 2);
	}

	.error {
		color: var(--fa-urgent);
	}

	button,
	select {
		min-height: var(--fa-touch);
		border-radius: var(--fa-radius);
	}
</style>
