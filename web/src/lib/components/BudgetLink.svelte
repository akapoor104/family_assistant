<!-- A card in Settings that leads admins to the AI budget. Members who are not admins see nothing. -->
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
	<section class="card" aria-labelledby="budget-link-heading">
		<h2 id="budget-link-heading">AI budget</h2>
		<p><a href="/settings/budget">Open the AI budget</a>: what online AI has cost this month and the limits.</p>
	</section>
{/if}
