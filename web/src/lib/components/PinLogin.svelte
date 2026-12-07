<!--
	Sign in with a PIN on an enrolled device: a profile picker, then the PIN
	pad. A browser that is not enrolled is told so and pointed to Google.
-->
<script lang="ts">
	import { ApiError, explain, getJson, postAnon } from '#lib/api.ts';
	import PinPad from '#lib/components/PinPad.svelte';
	import { wording } from '#lib/people.ts';

	interface Profile {
		id: string;
		name: string;
		locked: boolean;
	}
	interface Profiles {
		device: { name: string; kind: string };
		profiles: Profile[];
	}

	interface Props {
		/** Where to go after signing in. */
		onsignedin?: () => void;
	}

	let { onsignedin = () => window.location.assign('/') }: Props = $props();

	let data = $state<Profiles | null>(null);
	let notEnrolled = $state(false);
	let error = $state('');
	let chosen = $state<Profile | null>(null);
	let busy = $state(false);

	async function load() {
		try {
			data = await getJson<Profiles>('/api/pin/profiles');
		} catch (e) {
			if (e instanceof ApiError && e.status === 404) notEnrolled = true;
			else error = explain(e);
		}
	}

	$effect(() => {
		load();
	});

	async function signIn(pin: string) {
		if (!chosen) return;
		busy = true;
		error = '';
		try {
			await postAnon('/api/pin/login', { member_id: chosen.id, pin });
			onsignedin();
		} catch (e) {
			error = explain(e);
			if (e instanceof ApiError && e.code === 'locked') {
				await load();
				chosen = null;
			}
		} finally {
			busy = false;
		}
	}
</script>

<section class="card" aria-labelledby="pin-heading">
	<h1 id="pin-heading">{wording('Sign in with your PIN', 'Who are you?')}</h1>

	{#if notEnrolled}
		<p>
			{wording(
				'This device is not set up for PIN sign-in. An admin can enrol it in Settings.',
				'This device is not ready yet. Ask a parent.'
			)}
		</p>
	{:else if data === null}
		{#if !error}<p class="muted">Loading…</p>{/if}
	{:else if chosen}
		<p>{wording(`PIN for ${chosen.name}`, `Hi ${chosen.name}! Type your number.`)}</p>
		<PinPad disabled={busy} onsubmit={signIn} />
		<p><button type="button" class="link" onclick={() => ((chosen = null), (error = ''))}>
			{wording('Choose someone else', 'Not me')}
		</button></p>
	{:else if data.profiles.length === 0}
		<p>{wording('Nobody can sign in with a PIN on this device yet.', 'Nobody is ready yet. Ask a parent.')}</p>
	{:else}
		<ul class="profiles">
			{#each data.profiles as p (p.id)}
				<li>
					<button type="button" disabled={p.locked} onclick={() => ((chosen = p), (error = ''))}>
						{p.name}
						{#if p.locked}<span class="muted">{wording('Locked: ask a parent to unlock', 'Ask a parent')}</span>{/if}
					</button>
				</li>
			{/each}
		</ul>
	{/if}

	{#if error}<p class="error" role="alert">{error}</p>{/if}

	<p class="muted"><a href="/auth/google/start">{wording('Sign in with Google instead', 'Grown-ups: sign in with Google')}</a></p>
</section>

<style>
	.profiles {
		list-style: none;
		margin: 0;
		padding: 0;
		display: grid;
		gap: var(--fa-space);
	}

	.profiles button {
		display: flex;
		gap: var(--fa-space);
		align-items: center;
		justify-content: center;
		width: 100%;
		min-height: var(--fa-touch);
		border-radius: var(--fa-radius);
		border: 2px solid var(--fa-border);
		background: var(--fa-surface);
		color: var(--fa-text);
		font-size: 1.15em;
	}

	.profiles button:disabled {
		opacity: 0.7;
	}

	.error {
		color: var(--fa-urgent);
	}

	.link {
		background: none;
		border: none;
		color: var(--fa-accent);
		text-decoration: underline;
		cursor: pointer;
		min-width: var(--fa-touch);
	}
</style>
