<!--
	Devices (admins): enrol this browser so PIN sign-in works here, and revoke
	devices that are lost. A shared device keeps no offline copy of anyone's
	data. Shows nothing to members who are not admins.
-->
<script lang="ts">
	import { ApiError, explain, getJson, postJson } from '#lib/api.ts';
	import { wording, type Device, type Member } from '#lib/people.ts';

	let devices = $state<Device[] | null>(null);
	let members: Member[] = $state([]);
	let hidden = $state(false);
	let error = $state('');
	let busy = $state(false);

	let name = $state('');
	let kind: 'personal' | 'shared' = $state('shared');
	let owner = $state('');

	async function load() {
		try {
			devices = (await getJson<{ devices: Device[] }>('/api/devices')).devices;
			members = (await getJson<{ members: Member[] }>('/api/members')).members;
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

	function enrol(event: Event) {
		event.preventDefault();
		const body: Record<string, unknown> = { name, kind };
		if (kind === 'personal') body.member_id = owner;
		return run(async () => {
			await postJson('/api/devices', body);
			name = '';
		});
	}

	const revoke = (d: Device) =>
		run(() => postJson(`/api/devices/${encodeURIComponent(d.id)}/revoke`));

	const ownerName = (id: string | null) => members.find((m) => m.id === id)?.name ?? '';
	const active = $derived((devices ?? []).filter((d) => !d.revoked_at));
	const revoked = $derived((devices ?? []).filter((d) => d.revoked_at));
</script>

{#if !hidden}
	<section class="card" aria-labelledby="devices-heading">
		<h2 id="devices-heading">Devices</h2>
		<p class="muted">
			{wording(
				'PIN sign-in works only on devices enrolled here. Enrolling remembers this browser.',
				'Tablets and phones that can use a PIN.'
			)}
		</p>
		{#if error}<p class="error" role="alert">{error}</p>{/if}

		{#if devices === null}
			{#if !error}<p class="muted">Loading…</p>{/if}
		{:else}
			{#if active.length === 0}
				<p class="muted">No devices are enrolled.</p>
			{:else}
				<ul class="devices">
					{#each active as d (d.id)}
						<li>
							<strong>{d.name}</strong>
							<span class="muted">
								{d.kind === 'shared' ? 'Shared' : `Personal (${ownerName(d.member_id)})`}
								{#if d.current}· This device{/if}
							</span>
							<button type="button" disabled={busy} aria-label={`Revoke ${d.name}`} onclick={() => revoke(d)}>
								Revoke
							</button>
						</li>
					{/each}
				</ul>
			{/if}
			{#if revoked.length > 0}
				<p class="muted">Revoked: {revoked.map((d) => d.name).join(', ')}</p>
			{/if}

			<form onsubmit={enrol}>
				<h3>{wording('Enrol this device', 'Add this device')}</h3>
				<label>
					Name
					<input bind:value={name} required maxlength="80" placeholder="Kitchen tablet" />
				</label>
				<fieldset>
					<legend>Whose is it?</legend>
					<label class="check">
						<input type="radio" name="device-kind" value="shared" bind:group={kind} />
						Shared: the family's
					</label>
					<label class="check">
						<input type="radio" name="device-kind" value="personal" bind:group={kind} />
						Personal: one person's
					</label>
				</fieldset>
				{#if kind === 'personal'}
					<label>
						Owner
						<select bind:value={owner} required>
							<option value="">Choose…</option>
							{#each members as m (m.id)}
								<option value={m.id}>{m.name}</option>
							{/each}
						</select>
					</label>
				{/if}
				<button type="submit" disabled={busy || !name.trim() || (kind === 'personal' && !owner)}>
					Enrol this device
				</button>
			</form>
		{/if}
	</section>
{/if}

<style>
	.devices {
		list-style: none;
		margin: 0 0 calc(var(--fa-space) * 2);
		padding: 0;
		display: grid;
		gap: var(--fa-space);
	}

	.devices li {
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
		margin: 0;
	}

	label {
		display: grid;
		gap: calc(var(--fa-space) / 2);
	}

	label.check {
		display: flex;
		align-items: center;
		gap: var(--fa-space);
		min-height: var(--fa-touch);
	}

	label.check input {
		min-height: auto;
		width: 1.25em;
		height: 1.25em;
	}

	fieldset {
		border: 1px solid var(--fa-border);
		border-radius: var(--fa-radius);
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
