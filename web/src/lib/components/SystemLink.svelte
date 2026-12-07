<!-- A card in Settings that leads admins to the System screen. Members who are not admins see nothing. -->
<script lang="ts">
	import { getMe } from '#lib/api.ts';

	let admin = $state(false);

	$effect(() => {
		getMe()
			.then((me) => (admin = me.member.role === 'admin'))
			.catch(() => (admin = false));
	});
</script>

{#if admin}
	<section class="card" aria-labelledby="system-link-heading">
		<h2 id="system-link-heading">System</h2>
		<p><a href="/settings/system">Open the System screen</a>: plugin health, failed events, backup and disk space.</p>
	</section>
{/if}
