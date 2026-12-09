<script lang="ts">
	import { getMe, postJson } from '#lib/api.ts';
	import BudgetLink from '#lib/components/BudgetLink.svelte';
	import Delegates from '#lib/components/Delegates.svelte';
	import Devices from '#lib/components/Devices.svelte';
	import Enablement from '#lib/components/Enablement.svelte';
	import GoogleSync from '#lib/components/GoogleSync.svelte';
	import HubDisplays from '#lib/components/HubDisplays.svelte';
	import Households from '#lib/components/Households.svelte';
	import Members from '#lib/components/Members.svelte';
	import NotificationSettings from '#lib/components/NotificationSettings.svelte';
	import ModePicker from '#lib/components/ModePicker.svelte';
	import PluginAdmin from '#lib/components/PluginAdmin.svelte';
	import SignOut from '#lib/components/SignOut.svelte';
	import SystemLink from '#lib/components/SystemLink.svelte';
	import { mode } from '#lib/mode.svelte.ts';
	import { wording } from '#lib/people.ts';
	import type { Mode } from '#lib/modes.ts';

	// Sections from ARCHITECTURE section 12; each arrives with its own work package.
	const upcoming = ['Backup'];

	/** A child's mode is set by a guardian, so they get no picker. */
	let isChild = $state(false);
	getMe()
		.then((me) => (isChild = me.member.role === 'child'))
		.catch(() => {});

	/** Applies the mode here at once, and tells the server so it follows the member. */
	async function pick(m: Mode) {
		const before = mode.current;
		mode.set(m);
		let me;
		try {
			me = await getMe();
		} catch {
			// Signed out (and tests have no server): keep it local.
			return;
		}
		try {
			await postJson(`/api/members/${encodeURIComponent(me.member.id)}/mode`, { mode: m });
		} catch {
			// The server refused: show what the server has.
			mode.set(before);
		}
	}
</script>

<svelte:head>
	<title>Settings · Family Assistant</title>
</svelte:head>

<h1>Settings</h1>

<div class="stack">
	{#if !isChild}
		<section class="card">
			<ModePicker value={mode.current} onchange={pick} />
		</section>
	{/if}

	<NotificationSettings />

	{#if !isChild}
		<GoogleSync />
	{/if}

	<Members />

	<Households />

	<Devices />

	<HubDisplays />

	<Delegates />

	<Enablement />

	<section class="card" aria-labelledby="sharing-link-heading">
		<h2 id="sharing-link-heading">{wording('Sharing', 'Who sees what')}</h2>
		<p>
			<a href="/settings/sharing">
				{wording(
					'Choose who sees each plugin, and see who looked at your data.',
					'Choose who sees your things, and see who looked.'
				)}
			</a>
		</p>
	</section>

	<PluginAdmin />

	<BudgetLink />

	<SystemLink />

	<SignOut />

	<section class="card" aria-labelledby="later-heading">
		<h2 id="later-heading">Coming later</h2>
		<ul>
			{#each upcoming as name (name)}
				<li class="muted">{name}</li>
			{/each}
		</ul>
	</section>

	<section class="card" aria-labelledby="authors-heading">
		<h2 id="authors-heading">For plugin authors</h2>
		<p><a href="/gallery">View gallery</a>: every screen component in every mode.</p>
	</section>
</div>

<style>
	.stack {
		display: grid;
		gap: calc(var(--fa-space) * 2);
	}
</style>
