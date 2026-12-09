<!--
	An attachment: opens through the server (which checks who may see it),
	with an optional delete. Read-only modes show the name only.
-->
<script lang="ts">
	import Node from '../Node.svelte';
	import { formatSize, viewContext } from '../context.ts';
	import type { Component, FileRef, Payload } from '../types.ts';

	let { component: c }: { component: Component } = $props();
	const ctx = viewContext();
	const file = $derived(c.file as FileRef);
	const href = $derived(ctx.handlers.fileUrl?.(file.id) ?? `/api/files/${encodeURIComponent(file.id)}`);
	const KIND: Record<string, string> = {
		'application/pdf': 'PDF',
		'text/plain': 'Text'
	};
	const kind = $derived(KIND[file.type] ?? (file.type.startsWith('image/') ? 'Image' : 'File'));
	const remove = $derived(
		typeof c.delete_action === 'string'
			? ({
					type: 'button',
					label: 'Remove',
					action: c.delete_action,
					payload: (c.payload as Payload | undefined) ?? {},
					style: 'danger',
					confirm: `Remove ${file.name}?`
				} as Component)
			: undefined
	);
</script>

<div class="file" data-component="file">
	<span class="icon" aria-hidden="true">📄</span>
	<span class="name">
		{#if ctx.tokens.readOnly}
			{file.name}
		{:else}
			<a {href} target="_blank" rel="noopener">{file.name}{" "}<span class="fa-visually-hidden">(opens in a new tab)</span></a>
		{/if}
		<span class="fa-muted">{kind}, {formatSize(file.size)}</span>
	</span>
	{#if remove}<Node component={remove} />{/if}
</div>

<style>
	.file {
		display: flex;
		flex-wrap: wrap;
		align-items: center;
		gap: var(--fa-space);
		padding: var(--fa-space);
		border: 1px solid var(--fa-border);
		border-radius: var(--fa-radius);
		background: var(--fa-surface);
	}
	.name {
		flex: 1 1 12rem;
		display: flex;
		flex-direction: column;
	}
	a {
		min-height: var(--fa-touch);
		line-height: var(--fa-touch);
		font-weight: 600;
	}
</style>
