<!--
	A number pad for PINs (4 to 8 digits). Big buttons through the mode's touch
	target, so it works for small fingers and for Senior mode alike. The PIN is
	shown only as dots.
-->
<script lang="ts">
	import { wording } from '#lib/people.ts';

	interface Props {
		/** Called with the digits when the person presses the done button. */
		onsubmit: (pin: string) => void;
		disabled?: boolean;
	}

	let { onsubmit, disabled = false }: Props = $props();

	const MIN = 4;
	const MAX = 8;
	const digits = ['1', '2', '3', '4', '5', '6', '7', '8', '9'];

	let pin = $state('');

	function press(d: string) {
		if (pin.length < MAX) pin += d;
	}

	function submit() {
		if (pin.length >= MIN && !disabled) {
			const entered = pin;
			pin = '';
			onsubmit(entered);
		}
	}
</script>

<div class="pad" role="group" aria-label={wording('PIN pad', 'Number pad')}>
	<p class="dots" role="img" aria-label={`${pin.length} digit${pin.length === 1 ? '' : 's'} entered`}>
		{#each Array.from({ length: MAX }, (_, i) => i) as i (i)}
			<span class:filled={i < pin.length}></span>
		{/each}
	</p>
	<div class="keys">
		{#each digits as d (d)}
			<button type="button" {disabled} onclick={() => press(d)}>{d}</button>
		{/each}
		<button type="button" {disabled} aria-label="Delete last digit" onclick={() => (pin = pin.slice(0, -1))}>
			⌫
		</button>
		<button type="button" {disabled} onclick={() => press('0')}>0</button>
		<button type="button" class="go" disabled={disabled || pin.length < MIN} onclick={submit}>
			{wording('Sign in', 'Go')}
		</button>
	</div>
</div>

<style>
	.pad {
		display: grid;
		gap: var(--fa-space);
		justify-items: center;
	}

	.dots {
		display: flex;
		gap: var(--fa-space);
		margin: 0;
		min-height: var(--fa-touch);
		align-items: center;
	}

	.dots span {
		width: calc(var(--fa-space) * 1.5);
		height: calc(var(--fa-space) * 1.5);
		border-radius: 50%;
		border: 2px solid var(--fa-border);
	}

	.dots span.filled {
		background: var(--fa-text);
	}

	.keys {
		display: grid;
		grid-template-columns: repeat(3, var(--fa-touch));
		gap: var(--fa-space);
	}

	button {
		min-width: var(--fa-touch);
		min-height: var(--fa-touch);
		border-radius: var(--fa-radius);
		border: 2px solid var(--fa-border);
		background: var(--fa-surface);
		color: var(--fa-text);
		font-size: 1.25em;
	}

	button.go {
		background: var(--fa-accent);
		color: var(--fa-on-accent);
		border-color: var(--fa-accent);
		font-size: 1em;
	}

	button:disabled {
		opacity: 0.5;
	}
</style>
