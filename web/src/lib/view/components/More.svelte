<!-- "Show all" for lists longer than the mode's items-per-screen. -->
<script lang="ts">
	import { viewContext } from '../context.ts';

	interface Props {
		hidden: number;
		onshow: () => void;
	}

	let { hidden, onshow }: Props = $props();
	const ctx = viewContext();
</script>

{#if hidden > 0}
	{#if ctx.tokens.readOnly}
		<p class="fa-muted">and {hidden} more</p>
	{:else}
		<button type="button" class="fa-more" onclick={onshow}>Show {hidden} more</button>
	{/if}
{/if}
