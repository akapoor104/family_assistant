<script lang="ts">
	import { MODES, TOKENS, type Mode } from '#lib/modes.ts';

	interface Props {
		value: Mode;
		onchange: (mode: Mode) => void;
	}

	let { value, onchange }: Props = $props();
</script>

<fieldset>
	<legend>Display mode</legend>
	{#each MODES as m (m)}
		<label>
			<input
				type="radio"
				name="mode"
				value={m}
				checked={value === m}
				onchange={() => onchange(m)}
			/>
			{TOKENS[m].label}
		</label>
	{/each}
</fieldset>

<style>
	fieldset {
		border: 1px solid var(--fa-border);
		border-radius: var(--fa-radius);
		padding: var(--fa-space) calc(var(--fa-space) * 2);
		margin: 0;
	}

	label {
		display: flex;
		align-items: center;
		gap: var(--fa-space);
		min-height: var(--fa-touch);
	}

	input {
		min-height: auto;
		width: 1.25em;
		height: 1.25em;
		accent-color: var(--fa-accent);
	}
</style>
