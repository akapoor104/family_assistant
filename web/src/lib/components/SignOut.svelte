<script lang="ts">
	import { explain } from '#lib/api.ts';
	import { signOut } from '#lib/signout.ts';
	import { wording } from '#lib/people.ts';

	let { onsignedout = () => window.location.assign('/') }: { onsignedout?: () => void } = $props();

	let busy = $state(false);
	let error = $state('');

	async function go() {
		busy = true;
		error = '';
		try {
			await signOut();
			onsignedout();
		} catch (e) {
			error = explain(e);
			busy = false;
		}
	}
</script>

<section class="card" aria-labelledby="signout-heading">
	<h2 id="signout-heading">{wording('Sign out', 'Leave')}</h2>
	<button type="button" onclick={go} disabled={busy}>
		{wording('Sign out of this device', 'Sign out')}
	</button>
	{#if error}<p role="alert">{error}</p>{/if}
</section>
