<!--
	Members: admins invite people, set roles, generation and PIN permission,
	link parents to children; a parent sets a child's mode and PIN and unlocks the
	profile; everyone sees themselves. What each person may do is decided by
	the server; this screen only offers the controls that will work.
-->
<script lang="ts">
	import { explain, getJson, getMe, postJson, deleteJson, type Me } from '#lib/api.ts';
	import { mode } from '#lib/mode.svelte.ts';
	import { MODES, TOKENS, isMode } from '#lib/modes.ts';
	import MemberData from './MemberData.svelte';
	import {
		GENERATION_LABELS,
		ROLE_LABELS,
		generationsFor,
		wording,
		type Member,
		type Role
	} from '#lib/people.ts';

	let me = $state<Me | null>(null);
	let members = $state<Member[] | null>(null);
	let error = $state('');
	let busy = $state(false);

	// Invite form.
	let name = $state('');
	let role: Role = $state('adult');
	let email = $state('');
	let inviteGuardians: string[] = $state([]);
	// A PIN being typed, by member id.
	let pins: Record<string, string> = $state({});

	const isAdmin = $derived(me?.member.role === 'admin');
	const adults = $derived((members ?? []).filter((m) => m.role !== 'child'));
	const nameOf = (id: string) => members?.find((m) => m.id === id)?.name ?? id;

	async function load() {
		try {
			me = await getMe();
			members = (await getJson<{ members: Member[] }>('/api/members')).members;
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

	const isGuardianOf = (m: Member) => !!me?.children?.some((c) => c.id === m.id);
	const isSelf = (m: Member) => m.id === me?.member.id;
	const canSetMode = (m: Member) => (m.role === 'child' ? isGuardianOf(m) : isSelf(m));
	const canSetPin = (m: Member) =>
		m.role === 'child' ? isGuardianOf(m) : isSelf(m) && m.pin.allowed;
	const canUnlock = (m: Member) =>
		m.pin.locked && (m.role === 'child' ? isGuardianOf(m) : isAdmin);

	function invite(event: Event) {
		event.preventDefault();
		const body: Record<string, unknown> = { name, role };
		if (role === 'child') body.guardians = inviteGuardians;
		else body.email = email;
		return run(async () => {
			await postJson('/api/members', body);
			name = '';
			email = '';
			inviteGuardians = [];
		});
	}

	const post = (m: Member, action: string, body: unknown) =>
		run(() => postJson(`/api/members/${encodeURIComponent(m.id)}/${action}`, body));

	function setPin(m: Member, event: Event) {
		event.preventDefault();
		const pin = pins[m.id] ?? '';
		return run(async () => {
			await postJson(`/api/members/${encodeURIComponent(m.id)}/pin`, { pin });
			pins[m.id] = '';
		});
	}

	function changeMode(m: Member, value: string) {
		if (isSelf(m) && isMode(value)) mode.set(value);
		return post(m, 'mode', { mode: value });
	}

	const setGeneration = (m: Member, value: string) =>
		post(m, 'generation', { generation: value === '' ? null : value });

	const addGuardian = (m: Member, guardian: string) =>
		post(m, 'guardians', { guardian_id: guardian });
	const removeGuardian = (m: Member, guardian: string) =>
		run(() =>
			deleteJson(
				`/api/members/${encodeURIComponent(m.id)}/guardians/${encodeURIComponent(guardian)}`
			)
		);

	function toggleGuardian(id: string, on: boolean) {
		inviteGuardians = on ? [...inviteGuardians, id] : inviteGuardians.filter((g) => g !== id);
	}
</script>

<section class="card" aria-labelledby="members-heading">
	<h2 id="members-heading">{wording('Members', 'Family')}</h2>
	{#if error}<p class="error" role="alert">{error}</p>{/if}

	{#if members === null}
		{#if !error}<p class="muted">Loading…</p>{/if}
	{:else}
		{#if isAdmin}
			<p id="generation-help" class="muted">
				{wording(
					'Generation decides who a plugin shared with "parents" or "grandparents" reaches. Not set, it is worked out from who is whose parent.',
					'Generation says who are the parents and grandparents.'
				)}
			</p>
		{/if}
		<ul class="people">
			{#each members as m (m.id)}
				<li>
					<article aria-label={m.name}>
						<h3>
							{m.name}
							<span class="muted">{ROLE_LABELS[m.role]}{#if m.email} · {m.email}{/if}</span>
						</h3>

						{#if canSetMode(m)}
							<label>
								{wording('Display mode', 'Look')}
								<select
									disabled={busy}
									value={m.mode}
									onchange={(e) => changeMode(m, e.currentTarget.value)}
								>
									{#each MODES as option (option)}
										<option value={option}>{TOKENS[option].label}</option>
									{/each}
								</select>
							</label>
						{/if}

						{#if isAdmin && m.role !== 'child'}
							<label>
								{wording('Role', 'Job')}
								<select
									disabled={busy}
									value={m.role}
									onchange={(e) => post(m, 'role', { role: e.currentTarget.value })}
								>
									<option value="adult">{ROLE_LABELS.adult}</option>
									<option value="admin">{ROLE_LABELS.admin}</option>
								</select>
							</label>
							<label class="check">
								<input
									type="checkbox"
									disabled={busy}
									checked={m.pin.allowed}
									onchange={(e) => post(m, 'pin-allowed', { allowed: e.currentTarget.checked })}
								/>
								{wording('Allow PIN sign-in on enrolled devices', 'Can use a PIN')}
							</label>
						{/if}

						{#if isAdmin}
							<label>
								{wording('Generation', 'Who they are')}
								<select
									disabled={busy}
									value={m.generation ?? ''}
									aria-describedby="generation-help"
									onchange={(e) => setGeneration(m, e.currentTarget.value)}
								>
									<option value="">Not set</option>
									{#each generationsFor(m.role) as g (g)}
										<option value={g}>{GENERATION_LABELS[g]}</option>
									{/each}
								</select>
							</label>
						{/if}

						{#if m.role === 'child'}
							<div class="muted">
								Parents:
								{#each m.guardians as g (g)}
									<span class="parent">
										{nameOf(g)}
										{#if isAdmin}
											<button
												type="button"
												class="small"
												disabled={busy || m.guardians.length < 2}
												aria-label={`Remove ${nameOf(g)} as parent of ${m.name}`}
												onclick={() => removeGuardian(m, g)}>Remove</button
											>
										{/if}
									</span>
								{/each}
							</div>
							{#if isAdmin}
								<label>
									{wording('Add a parent', 'Add a grown-up')}
									<select
										disabled={busy}
										value=""
										aria-label={`Add a parent to ${m.name}`}
										onchange={(e) => e.currentTarget.value && addGuardian(m, e.currentTarget.value)}
									>
										<option value="">Choose…</option>
										{#each adults.filter((a) => !m.guardians.includes(a.id)) as a (a.id)}
											<option value={a.id}>{a.name}</option>
										{/each}
									</select>
								</label>
							{/if}
						{/if}

						{#if canSetPin(m)}
							<form onsubmit={(e) => setPin(m, e)}>
								<label>
									{m.pin.set ? 'New PIN' : 'PIN'} (4 to 8 digits)
									<input
										type="password"
										inputmode="numeric"
										autocomplete="off"
										pattern="[0-9]{'{4,8}'}"
										bind:value={pins[m.id]}
									/>
								</label>
								<button type="submit" disabled={busy || !/^[0-9]{4,8}$/.test(pins[m.id] ?? '')}>
									{m.pin.set ? 'Change PIN' : 'Set PIN'}
								</button>
							</form>
						{/if}

						{#if m.pin.locked}
							<p class="warn">
								{wording('PIN locked after too many wrong tries.', 'Locked.')}
								{#if canUnlock(m)}
									<button type="button" disabled={busy} onclick={() => post(m, 'unlock', {})}>
										Unlock {m.name}
									</button>
								{/if}
							</p>
						{/if}

						{#if isAdmin}
							<MemberData member={m} ondeleted={load} />
						{/if}
					</article>
				</li>
			{/each}
		</ul>

		{#if isAdmin}
			<form class="invite" onsubmit={invite} aria-labelledby="invite-heading">
				<h3 id="invite-heading">{wording('Invite someone', 'Add a person')}</h3>
				<label>
					Name
					<input bind:value={name} required maxlength="80" />
				</label>
				<label>
					Role
					<select bind:value={role}>
						<option value="adult">{ROLE_LABELS.adult}</option>
						<option value="admin">{ROLE_LABELS.admin}</option>
						<option value="child">{ROLE_LABELS.child}</option>
					</select>
				</label>
				{#if role === 'child'}
					<fieldset>
						<legend>Parents</legend>
						{#each adults as a (a.id)}
							<label class="check">
								<input
									type="checkbox"
									checked={inviteGuardians.includes(a.id)}
									onchange={(e) => toggleGuardian(a.id, e.currentTarget.checked)}
								/>
								{a.name}
							</label>
						{/each}
					</fieldset>
				{:else}
					<label>
						Google email
						<input type="email" bind:value={email} required />
					</label>
				{/if}
				<button type="submit" disabled={busy || !name.trim()}>
					{role === 'child' ? 'Add child' : 'Invite'}
				</button>
			</form>
		{/if}
	{/if}
</section>

<style>
	.people {
		list-style: none;
		margin: 0 0 calc(var(--fa-space) * 2);
		padding: 0;
		display: grid;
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

	.warn {
		color: var(--fa-attention);
		margin: 0;
	}

	button,
	select,
	input {
		min-height: var(--fa-touch);
		border-radius: var(--fa-radius);
	}

	button.small {
		margin-left: var(--fa-space);
	}

	.parent {
		margin-right: var(--fa-space);
	}
</style>
