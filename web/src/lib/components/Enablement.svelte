<!--
	Settings → Plugins: which plugins are on for me, my children and my
	households (second step of DESIGN_SPEC section 4), and, for admins, which
	plugins are available to the family (first step). Turning a plugin off asks
	whether to keep or delete its data. Wording comes from the `wording` token.
-->
<script lang="ts">
	import { ApiError, explain, getJson } from '#lib/api.ts';
	import { putJson } from '#lib/api.ts';
	import { wording } from '#lib/people.ts';

	interface Item {
		id: string;
		name: string;
		family: string;
		description: string;
		on?: boolean;
		available?: boolean;
		enabled_count?: number;
	}
	interface SubjectEntry {
		id: string;
		kind: 'member' | 'household';
		name: string;
		relation: 'self' | 'child' | 'household';
		can_change: boolean;
		plugins: Item[];
	}
	interface Pending {
		subject: SubjectEntry;
		plugin: Item;
	}

	let subjects: SubjectEntry[] | null = $state(null);
	let family: Item[] | null = $state(null);
	let isAdmin = $state(false);
	let error = $state('');
	let busy = $state(false);
	let asking: Pending | null = $state(null);
	let withdrawing: Item | null = $state(null);

	async function load() {
		try {
			subjects = (await getJson<{ subjects: SubjectEntry[] }>('/api/enablement')).subjects;
		} catch (e) {
			subjects = [];
			error = explain(e);
		}
		try {
			family = (await getJson<{ plugins: Item[] }>('/api/admin/availability')).plugins;
			isAdmin = true;
		} catch (e) {
			if (!(e instanceof ApiError && (e.code === 'not_admin' || e.status === 401))) error = explain(e);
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

	const relationWords = (s: SubjectEntry) =>
		s.relation === 'self'
			? wording('For me', 'Me')
			: s.relation === 'child'
				? `For ${s.name}`
				: `For the ${s.name} household`;

	function toggle(s: SubjectEntry, p: Item) {
		if (p.on) {
			asking = { subject: s, plugin: p };
			return;
		}
		return run(() => putJson(`/api/enablement/${encodeURIComponent(p.id)}`, { subject: s.id, on: true }));
	}

	function turnOff(data: 'keep' | 'delete') {
		const a = asking;
		if (!a) return;
		asking = null;
		return run(() =>
			putJson(`/api/enablement/${encodeURIComponent(a.plugin.id)}`, { subject: a.subject.id, on: false, data })
		);
	}

	function setAvailable(p: Item, available: boolean) {
		if (!available && (p.enabled_count ?? 0) > 0) {
			withdrawing = p;
			return;
		}
		return run(() => putJson(`/api/admin/availability/${encodeURIComponent(p.id)}`, { available }));
	}

	function withdraw() {
		const p = withdrawing;
		if (!p) return;
		withdrawing = null;
		return run(() => putJson(`/api/admin/availability/${encodeURIComponent(p.id)}`, { available: false }));
	}
</script>

<section class="card" aria-labelledby="enablement-heading">
	<h2 id="enablement-heading">Turn plugins on</h2>
	{#if error}<p class="error" role="alert">{error}</p>{/if}
	{#if subjects === null}
		<p class="muted">Loading…</p>
	{:else}
		{#each subjects as s (s.id)}
			<fieldset>
				<legend>{relationWords(s)}</legend>
				{#if s.plugins.length === 0}
					<p class="muted">
						{wording('Nothing is available yet. An admin chooses what the family can use.', 'Nothing yet.')}
					</p>
				{:else}
					<ul>
						{#each s.plugins as p (p.id)}
							<li>
								<label>
									<input
										type="checkbox"
										checked={!!p.on}
										disabled={busy || !s.can_change}
										aria-label={`${p.name}, ${relationWords(s)}`}
										onchange={() => toggle(s, p)}
									/>
									{p.name}
								</label>
								{#if wording('full', 'simple') === 'full'}<span class="muted">{p.description}</span>{/if}
							</li>
						{/each}
					</ul>
				{/if}
			</fieldset>
		{/each}
		{#if asking}
			<div class="confirm" role="group" aria-label="Turn off">
				<p>
					Turn off {asking.plugin.name} for {asking.subject.name}? Keep what was saved, or delete it?
				</p>
				<button type="button" onclick={() => turnOff('keep')}>Turn off, keep my data</button>
				<button type="button" onclick={() => turnOff('delete')}>Turn off and delete my data</button>
				<button type="button" onclick={() => (asking = null)}>Cancel</button>
			</div>
		{/if}
	{/if}

	{#if isAdmin && family}
		<h3>Available to the family</h3>
		{#if family.length === 0}
			<p class="muted">No plugins are live yet.</p>
		{:else}
			<ul>
				{#each family as p (p.id)}
					<li>
						<label>
							<input
								type="checkbox"
								checked={!!p.available}
								disabled={busy}
								aria-label={`${p.name}, available to the family`}
								onchange={(e) => setAvailable(p, e.currentTarget.checked)}
							/>
							{p.name}
						</label>
						<span class="muted">{p.family}</span>
					</li>
				{/each}
			</ul>
		{/if}
		{#if withdrawing}
			<div class="confirm" role="group" aria-label="Withdraw plugin">
				<p>
					{withdrawing.name} is on for {withdrawing.enabled_count} of the family. Making it unavailable turns it off for
					everyone. Saved data is kept.
				</p>
				<button type="button" onclick={withdraw}>Make unavailable</button>
				<button type="button" onclick={() => (withdrawing = null)}>Cancel</button>
			</div>
		{/if}
	{/if}
</section>

<style>
	ul {
		list-style: none;
		padding: 0;
		margin: 0;
	}
	li {
		min-height: var(--fa-touch);
		display: flex;
		align-items: center;
		gap: var(--fa-space);
	}
	fieldset {
		margin: 0 0 var(--fa-space);
		border: 1px solid var(--fa-border);
		border-radius: var(--fa-radius);
	}
	.error {
		color: var(--fa-urgent);
	}
	.confirm {
		margin-top: var(--fa-space);
	}
	button {
		margin-right: var(--fa-space);
	}
</style>
