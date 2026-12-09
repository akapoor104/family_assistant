<!--
	Set up a hub display (WP-6.2): the admin's set-up link is opened on the
	display. The one-time code is in the link's fragment (never sent to the
	server by the browser, so it is in no log). Trading it gives this browser
	the display's long-lived cookie, then the hub page opens.
-->
<script lang="ts">
	interface Props {
		/** Test seam: where to go once set up. */
		onenrolled?: () => void;
	}
	let { onenrolled = () => location.assign('/hub') }: Props = $props();

	type Phase = 'working' | 'failed' | 'missing';
	let phase = $state<Phase>('working');

	$effect(() => {
		const code = location.hash.replace(/^#/, '');
		if (!code) {
			phase = 'missing';
			return;
		}
		// Do not leave the code in the address bar or history.
		history.replaceState(null, '', location.pathname);
		redeem(code);
	});

	async function redeem(code: string) {
		try {
			// No session and no cross-site token: this browser has neither.
			const resp = await fetch('/api/hub/enrol', {
				method: 'POST',
				credentials: 'same-origin',
				headers: { 'content-type': 'application/json' },
				body: JSON.stringify({ code })
			});
			if (resp.ok) onenrolled();
			else phase = 'failed';
		} catch {
			phase = 'failed';
		}
	}
</script>

<section class="card" role="status">
	{#if phase === 'working'}
		<h1>Setting up this display…</h1>
	{:else if phase === 'failed'}
		<h1>This link did not work</h1>
		<p>It may have expired (links last ten minutes) or been used already. Ask an admin for a new one in Settings, under Hub displays.</p>
	{:else}
		<h1>No set-up code</h1>
		<p>Open the full link an admin made in Settings, under Hub displays.</p>
	{/if}
</section>
