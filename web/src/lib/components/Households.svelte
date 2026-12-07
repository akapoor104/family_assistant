<!--
	Households: the homes in the family and who belongs to each. Everyone sees
	their own; admins create, rename and change membership.
-->
<script lang="ts">
	import { deleteJson, explain, getJson, getMe, postJson, type Me } from '#lib/api.ts';
	import { ROLE_LABELS, wording, type Household, type Member } from '#lib/people.ts';

	let me = $state<Me | null>(null);
	let households = $state<Household[] | null>(null);
	let everyone: Member[] = $state([]);
	let error = $state('');
	let busy = $state(false);
	let newName = $state('');
	let renames: Record<string, string> = $state({});

	const isAdmin = $derived(me?.member.role === 'admin');

	async function load() {
		try {
			me = await getMe();
			households = (await getJson<{ households: Household[] }>('/api/households')).households;
			if (me.member.role === 'admin') {
				everyone = (await getJson<{ members: Member[] }>('/api/members')).members;
			}
		} catch (e) {
			error = explain(e);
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

	const path = (h: Household, rest = '') => `/api/households/${encodeURIComponent(h.id)}${rest}`;

	function create(event: Event) {
		event.preventDefault();
		return run(async () => {
			await postJson('/api/households', { name: newName });
			newName = '';
		});
	}

	function rename(h: Household, event: Event) {
		event.preventDefault();
		return run(async () => {
			await postJson(path(h, '/rename'), { name: renames[h.id] });
			renames[h.id] = '';
		});
	}

	const add = (h: Household, memberId: string) =>
		run(() => postJson(path(h, '/members'), { member_id: memberId }));
	const remove = (h: Household, memberId: string) =>
		run(() => deleteJson(path(h, `/members/${encodeURIComponent(memberId)}`)));
</script>

<section class="card" aria-labelledby="households-heading">
	<h2 id="households-heading">{wording('Households', 'Homes')}</h2>
	{#if error}<p class="error" role="alert">{error}</p>{/if}

	{#if households === null}
		{#if !error}<p class="muted">Loading…</p>{/if}
	{:else if households.length === 0}
		<p class="muted">
			{wording('No households yet.', 'No homes yet.')}
		</p>
	{:else}
		<ul class="homes">
			{#each households as h (h.id)}
				<li>
					<article aria-label={h.name}>
						<h3>{h.name}</h3>
						<ul class="members">
							{#each h.members as m (m.id)}
								<li>
									{m.name} <span class="muted">{ROLE_LABELS[m.role]}</span>
									{#if isAdmin}
										<button
											type="button"
											disabled={busy}
											aria-label={`Remove ${m.name} from ${h.name}`}
											onclick={() => remove(h, m.id)}>Remove</button
										>
									{/if}
								</li>
							{/each}
						</ul>
						{#if isAdmin}
							<label>
								{wording('Add a member', 'Add a person')}
								<select
									disabled={busy}
									value=""
									aria-label={`Add a member to ${h.name}`}
									onchange={(e) => e.currentTarget.value && add(h, e.currentTarget.value)}
								>
									<option value="">Choose…</option>
									{#each everyone.filter((p) => !h.members.some((m) => m.id === p.id)) as p (p.id)}
										<option value={p.id}>{p.name}</option>
									{/each}
								</select>
							</label>
							<form onsubmit={(e) => rename(h, e)}>
								<label>
									Rename
									<input bind:value={renames[h.id]} maxlength="80" />
								</label>
								<button type="submit" disabled={busy || !(renames[h.id] ?? '').trim()}>
									Rename {h.name}
								</button>
							</form>
						{/if}
					</article>
				</li>
			{/each}
		</ul>
	{/if}

	{#if isAdmin}
		<form class="create" onsubmit={create}>
			<label>
				{wording('New household name', 'Name of the new home')}
				<input bind:value={newName} required maxlength="80" />
			</label>
			<button type="submit" disabled={busy || !newName.trim()}>
				{wording('Create household', 'Add home')}
			</button>
		</form>
	{/if}
</section>

<style>
	.homes,
	.members {
		list-style: none;
		margin: 0;
		padding: 0;
		display: grid;
		gap: var(--fa-space);
	}

	.homes {
		margin-bottom: calc(var(--fa-space) * 2);
		gap: calc(var(--fa-space) * 2);
	}

	article,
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
