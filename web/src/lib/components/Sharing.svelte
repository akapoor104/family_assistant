<!--
	Settings -> Sharing: for each subject the viewer manages (themselves, their
	children, their households) and each plugin, who sees what. The owner sets
	a level per audience; rules that cannot be changed show as locked rows.
	Consent itself is decided on the server; this only sets and explains.
-->
<script lang="ts">
	import { ApiError, explain, getJson, getMe, putJson } from '#lib/api.ts';
	import Audit from '#lib/components/Audit.svelte';
	import { mode } from '#lib/mode.svelte.ts';
	import { wording } from '#lib/people.ts';
	import {
		LEVELS,
		explicitLevel,
		kindName,
		levelMeaning,
		levelName,
		whyWords,
		type Audience,
		type SetLevel,
		type SharingEntry,
		type SharingResponse,
		type SharingSubject
	} from '#lib/sharing.ts';

	let subjects: SharingSubject[] = $state([]);
	let audiences: Audience[] = $state([]);
	let loaded = $state(false);
	let error = $state('');
	/** The member's own id, for their own audit log. */
	let meId = $state('');
	let pinSession = $state(false);
	/** Set when the server asks for a fresh Google sign-in. */
	let needSignIn = $state(false);
	/** Said aloud after a change. */
	let announce = $state('');
	let busy = $state(false);
	let auditOpen: Record<string, boolean> = $state({});

	/** Hubs show and never change; PIN sessions cannot change sharing at all. */
	const locked = $derived(mode.tokens.readOnly || pinSession);

	async function load() {
		try {
			const me = await getMe();
			meId = me.member.id;
			pinSession = me.pin_session === true;
		} catch (e) {
			error = explain(e);
			return;
		}
		try {
			const r = await getJson<SharingResponse>('/api/sharing');
			subjects = r.subjects;
			audiences = r.audiences;
		} catch (e) {
			// A child manages nothing; the server may say so with an error.
			if (!(e instanceof ApiError && ['adults_only', 'guardian_only', 'forbidden'].includes(e.code))) {
				error = explain(e);
			}
		}
		loaded = true;
	}

	$effect(() => {
		load();
	});

	/** Audiences a level can be given to for this subject: not the owner itself. */
	const audiencesFor = (s: SharingSubject) => audiences.filter((a) => a.audience !== s.id);

	/** A parent of a child always sees everything: a locked row, not a control. */
	function guardianRow(s: SharingSubject, e: SharingEntry, audience: string): boolean {
		return (
			s.relation === 'child' &&
			e.people.some((p) => p.id === audience && p.why === 'guardian')
		);
	}

	/** A child sees status words at most for money: Full is not offered. */
	function wordsOnly(e: SharingEntry, audience: string): boolean {
		return e.people.some((p) => p.id === audience && p.status_words_only);
	}

	function problem(err: unknown): string {
		if (err instanceof ApiError) {
			if (err.code === 'recent_sign_in_required') {
				needSignIn = true;
				return 'Please sign in with Google again, then change this once more. Sharing is a sensitive change.';
			}
			if (err.code === 'fixed_rule') {
				return 'This cannot be changed: it is a fixed rule. A parent always sees a child’s information, and a child sees only status words for money.';
			}
		}
		return explain(err);
	}

	async function setLevel(
		s: SharingSubject,
		e: SharingEntry,
		a: Audience,
		level: SetLevel,
		select: HTMLSelectElement
	) {
		busy = true;
		error = '';
		needSignIn = false;
		try {
			const updated = await putJson<SharingEntry>(`/api/sharing/${encodeURIComponent(e.id)}`, {
				subject: s.id,
				audience: a.audience,
				level
			});
			s.plugins = s.plugins.map((p) => (p.id === updated.id ? updated : p));
			announce = `${a.name}: ${e.name} for ${s.name} is now ${levelName(level)}.`;
		} catch (err) {
			error = problem(err);
			announce = '';
			// Put the control back to what is actually stored.
			select.value = explicitLevel(e, a.audience);
		} finally {
			busy = false;
		}
	}
</script>

<section class="card" aria-labelledby="sharing-heading">
	<h2 id="sharing-heading">{wording('Sharing', 'Who sees what')}</h2>
	<p class="muted">
		{wording(
			'You decide who sees your information. Choose a level for each person or group, for each plugin.',
			'You choose who can see your things.'
		)}
	</p>

	<dl class="levels" aria-label="What the levels mean">
		{#each LEVELS as l (l)}
			<dt>{levelName(l)}</dt>
			<dd>{levelMeaning(l)}</dd>
		{/each}
	</dl>

	<p class="status" role="status" aria-live="polite">{announce}</p>
	{#if error}<p class="error" role="alert">{error}</p>{/if}
	{#if needSignIn}
		<p>
			<a class="button" href="/auth/google/start">Sign in with Google again</a>
		</p>
	{/if}
	{#if pinSession}
		<p class="muted">
			You signed in with a PIN. To change sharing, sign in with Google. You can still see it here.
			<a href="/auth/google/start">Sign in with Google</a>
		</p>
	{/if}

	{#if !loaded && !error}
		<p class="muted">Loading…</p>
	{:else if loaded && subjects.length === 0}
		<p>
			{wording(
				'Only adults and parents can change sharing. A parent looks after what your things are shared with. You can still see who looked at your things below.',
				'Your parents look after who sees your things. You can see who looked at them below.'
			)}
		</p>
	{/if}
</section>

{#each subjects as s (s.id)}
	<section class="card" aria-labelledby="sub-{s.id}">
		<h2 id="sub-{s.id}">
			{s.relation === 'self' ? `${s.name} (you)` : s.name}
			<span class="muted tag">
				{s.relation === 'child' ? 'child' : s.relation === 'household' ? 'household' : ''}
			</span>
		</h2>
		{#if s.relation === 'household'}
			<p class="muted">The other adults in this household are told when you change this.</p>
		{/if}

		{#each s.plugins as e (e.id)}
			<fieldset>
				<legend>
					<span class="pname">{e.name}</span>
					<span class="muted">{kindName(e.kind)} · {e.on ? 'on' : 'off'}</span>
				</legend>
				{#if !e.on}
					<p class="muted">
						{wording(
							`Turned off for ${s.name}. Nothing is shared until it is turned on.`,
							'This is off, so nothing is shared.'
						)}
					</p>
				{:else}
					<ul class="rows">
						{#each audiencesFor(s) as a (a.audience)}
							{@const id = `lv-${s.id}-${e.id}-${a.audience}`}
							{@const current = explicitLevel(e, a.audience)}
							<li>
								<span id="{id}-name" class="aud">
									{a.name}
									{#if a.kind !== 'member'}<span class="muted">({a.kind})</span>{/if}
								</span>
								{#if guardianRow(s, e, a.audience)}
									<span class="fixed">
										Full, always. Parents always see their child's information.
									</span>
								{:else if locked}
									<span class="fixed">{levelName(current)}</span>
								{:else}
									<select
										{id}
										aria-labelledby="{id}-name"
										value={current}
										disabled={busy}
										onchange={(ev) =>
											setLevel(s, e, a, ev.currentTarget.value as SetLevel, ev.currentTarget)}
									>
										{#each LEVELS as l (l)}
											<option value={l} disabled={l === 'full' && wordsOnly(e, a.audience)}>
												{levelName(l)}
											</option>
										{/each}
									</select>
									{#if wordsOnly(e, a.audience)}
										<span class="muted note">Status words only, never amounts.</span>
									{/if}
								{/if}
							</li>
						{/each}
					</ul>
					<details>
						<summary>{wording('Who sees it today', 'Who sees it now')}</summary>
						<ul class="people">
							{#each e.people as p (p.id)}
								<li>
									{p.name}: {levelName(p.level)}{p.status_words_only ? ' (status words only)' : ''}
									<span class="muted">({whyWords(p.why)})</span>
								</li>
							{/each}
							{#if e.people.length === 0}<li class="muted">Nobody else.</li>{/if}
						</ul>
					</details>
				{/if}
			</fieldset>
		{/each}

		{#if s.plugins.length === 0}
			<p class="muted">No plugins are available here yet.</p>
		{/if}

		{#if s.relation !== 'self'}
			<button
				type="button"
				aria-expanded={auditOpen[s.id] === true}
				onclick={() => (auditOpen[s.id] = !auditOpen[s.id])}
			>
				{wording(`Who looked at ${s.name}'s data`, 'Who looked')}
			</button>
			{#if auditOpen[s.id]}
				<Audit subject={s.id} title={`Who looked at ${s.name}'s data`} level={3} />
			{/if}
		{/if}
	</section>
{/each}

{#if meId}
	<section class="card">
		<Audit
			subject={meId}
			title={wording('Who looked at my data', 'Who looked at my things')}
		/>
	</section>
{/if}

<style>
	.levels {
		display: grid;
		grid-template-columns: auto 1fr;
		gap: calc(var(--fa-space) / 2) var(--fa-space);
	}
	dt {
		font-weight: 600;
	}
	dd {
		margin: 0;
	}
	fieldset {
		border: 1px solid var(--fa-border);
		border-radius: var(--fa-radius);
		margin: var(--fa-space) 0;
		padding: var(--fa-space);
	}
	.pname {
		font-weight: 600;
	}
	.rows,
	.people {
		list-style: none;
		margin: 0;
		padding: 0;
		display: grid;
		gap: var(--fa-space);
	}
	.rows li {
		display: flex;
		flex-wrap: wrap;
		align-items: center;
		justify-content: space-between;
		gap: var(--fa-space);
	}
	.fixed {
		color: var(--fa-muted);
		font-style: italic;
	}
	.note {
		flex-basis: 100%;
	}
	.tag {
		font-size: 0.8em;
		font-weight: normal;
	}
	.error {
		color: var(--fa-urgent);
	}
	.status:empty {
		display: none;
	}
	select,
	button,
	.button,
	summary {
		min-height: var(--fa-touch);
		border-radius: var(--fa-radius);
	}
	select {
		min-width: var(--fa-touch);
	}
	.button {
		display: inline-flex;
		align-items: center;
		padding: 0 calc(var(--fa-space) * 2);
		background: var(--fa-accent);
		color: var(--fa-on-accent);
		text-decoration: none;
	}
	summary {
		display: flex;
		align-items: center;
		cursor: pointer;
	}
</style>
