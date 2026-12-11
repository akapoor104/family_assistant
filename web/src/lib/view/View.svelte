<!--
	The shared renderer for plugin screens (ARCHITECTURE section 12). Plugins
	never ship front-end code: they describe a screen and this draws it in the
	given mode. Everything mode-specific comes from the mode's tokens.
-->
<script lang="ts">
	import { TOKENS, cssVars, type Mode } from '#lib/modes.ts';
	import { setViewContext, type ViewContext } from './context.ts';
	import Node from './Node.svelte';
	import type { Component, ViewHandlers } from './types.ts';

	interface Props {
		view: Component;
		mode: Mode;
		handlers: ViewHandlers;
	}

	let { view, mode, handlers }: Props = $props();

	const ctx: ViewContext = $state({ mode: 'standard', tokens: TOKENS.standard, handlers: noHandlers() });
	$effect.pre(() => {
		ctx.mode = mode;
		ctx.tokens = TOKENS[mode];
		ctx.handlers = handlers;
	});
	setViewContext(ctx);

	function noHandlers(): ViewHandlers {
		return {
			action: () => Promise.reject(new Error('Not available.')),
			navigate: () => {}
		};
	}

	const style = $derived(
		Object.entries(cssVars(mode))
			.map(([k, v]) => `${k}: ${v}`)
			.join('; ')
	);
</script>

<!--
	Text size: the outer box starts from `medium`, the browser's own default
	text size (so a reader's text-size setting applies), and the inner box
	scales it by this view's mode. Never from the page's root size, which
	already carries the page's mode (DECISIONS 844).
-->
<div class="fa-view" data-mode={mode} {style}>
	<div class="fa-view-text">
		<Node component={view} />
	</div>
</div>

<style>
	.fa-view {
		background: var(--fa-bg);
		color: var(--fa-text);
		font-size: medium;
	}

	.fa-view-text {
		font-size: calc(var(--fa-text-scale) * 1em);
	}

	.fa-view :global(.fa-muted) {
		color: var(--fa-muted);
	}

	.fa-view :global(.fa-status-ok) {
		--fa-status: var(--fa-ok);
	}
	.fa-view :global(.fa-status-attention) {
		--fa-status: var(--fa-attention);
	}
	.fa-view :global(.fa-status-urgent) {
		--fa-status: var(--fa-urgent);
	}

	.fa-view :global(.fa-badge) {
		display: inline-block;
		padding: 0 calc(var(--fa-space) * 0.75);
		border: 1px solid var(--fa-status, var(--fa-border));
		border-radius: var(--fa-radius);
		color: var(--fa-status, var(--fa-muted));
		font-size: 0.875em;
		font-weight: 600;
	}

	.fa-view :global(.fa-error) {
		color: var(--fa-urgent);
		margin: calc(var(--fa-space) * 0.5) 0 0;
	}

	.fa-view :global(.fa-visually-hidden) {
		position: absolute;
		width: 1px;
		height: 1px;
		overflow: hidden;
		clip: rect(0 0 0 0);
		white-space: nowrap;
	}

	.fa-view :global(.fa-more) {
		margin-top: var(--fa-space);
		background: none;
		border: 1px solid var(--fa-border);
		border-radius: var(--fa-radius);
		color: var(--fa-accent);
		padding: 0 calc(var(--fa-space) * 1.5);
		cursor: pointer;
	}
</style>
