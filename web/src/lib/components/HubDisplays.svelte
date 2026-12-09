<!--
	Hub displays (admins; WP-6.2): make a wall display for a household, get the
	one-time set-up link to open on it, and revoke displays. Shows nothing to
	members who are not admins.
-->
<script lang="ts">
	import { ApiError, explain, getJson, postJson } from '#lib/api.ts';
	import type { HubDisplayInfo } from '#lib/hub.ts';
	import type { NameRef } from '#lib/api.ts';

	let displays = $state<HubDisplayInfo[] | null>(null);
	let households: NameRef[] = $state([]);
	let hidden = $state(false);
	let error = $state('');
	let busy = $state(false);

	let name = $state('');
	let household = $state('');
	/** The link just made; shown once. */
	let link = $state('');

	async function load() {
		try {
			displays = (await getJson<{ displays: HubDisplayInfo[] }>('/api/hub/displays')).displays;
			households = (await getJson<{ households: NameRef[] }>('/api/households')).households;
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

	function create(event: Event) {
		event.preventDefault();
		return run(async () => {
			const made = await postJson<{ enrol_path: string }>('/api/hub/displays', {
				name,
				household_id: household
			});
			link = location.origin + made.enrol_path;
			name = '';
		});
	}

	const revoke = (d: HubDisplayInfo) =>
		run(() => postJson(`/api/hub/displays/${encodeURIComponent(d.id)}/revoke`));

	const STATE: Record<HubDisplayInfo['state'], string> = {
		waiting: 'Waiting to be set up',
		enrolled: 'Set up',
		expired: 'Link expired',
		revoked: 'Revoked'
	};
	const active = $derived((displays ?? []).filter((d) => d.state !== 'revoked'));
</script>

{#if !hidden}
	<section class="card" aria-labelledby="hub-heading">
		<h2 id="hub-heading">Hub displays</h2>
		<p class="muted">
			A hub display is a wall screen showing one household's day: the time, today's tasks and
			summaries. It sees only what is shared with that household, at summary level, and cannot
			change anything.
		</p>
		{#if error}<p class="error" role="alert">{error}</p>{/if}

		{#if displays === null}
			{#if !error}<p class="muted">Loading…</p>{/if}
		{:else}
			{#if active.length === 0}
				<p class="muted">No displays.</p>
			{:else}
				<ul class="displays">
					{#each active as d (d.id)}
						<li>
							<strong>{d.name}</strong>
							<span class="muted">{d.household.name ?? d.household.id} · {STATE[d.state]}</span>
							<button
								type="button"
								disabled={busy}
								aria-label={`Revoke ${d.name}`}
								onclick={() => revoke(d)}
							>
								Revoke
							</button>
						</li>
					{/each}
				</ul>
			{/if}

			{#if link}
				<div class="link" role="status">
					<p>
						Open this link on the display within ten minutes. It works once. Anyone with it can
						set up a display, so do not share it.
					</p>
					<input readonly value={link} aria-label="Set-up link" onfocus={(e) => e.currentTarget.select()} />
					<button type="button" onclick={() => (link = '')}>Done</button>
				</div>
			{/if}

			<form onsubmit={create}>
				<h3>Add a display</h3>
				<label>
					Name
					<input bind:value={name} required maxlength="80" placeholder="Kitchen screen" />
				</label>
				<label>
					Household
					<select bind:value={household} required>
						<option value="">Choose…</option>
						{#each households as h (h.id)}
							<option value={h.id}>{h.name}</option>
						{/each}
					</select>
				</label>
				<button type="submit" disabled={busy || !name.trim() || !household}>Make set-up link</button>
			</form>
		{/if}
	</section>
{/if}

<style>
	.displays {
		list-style: none;
		margin: 0 0 calc(var(--fa-space) * 2);
		padding: 0;
		display: grid;
		gap: var(--fa-space);
	}

	.displays li {
		display: flex;
		flex-wrap: wrap;
		align-items: center;
		gap: var(--fa-space);
	}

	form,
	.link {
		display: grid;
		gap: var(--fa-space);
		justify-items: start;
		margin-bottom: calc(var(--fa-space) * 2);
	}

	.link input {
		width: 100%;
	}

	h3 {
		margin: 0;
	}

	label {
		display: grid;
		gap: calc(var(--fa-space) / 2);
	}

	.error {
		color: var(--fa-urgent);
	}

	button,
	select,
	input {
		min-height: var(--fa-touch);
		border-radius: var(--fa-radius);
	}
</style>
