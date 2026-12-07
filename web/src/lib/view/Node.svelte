<!-- One component of a screen: picks the renderer for its type, honours `hide_in`. -->
<script lang="ts">
	import { shown, viewContext } from './context.ts';
	import { componentFor } from './registry.ts';
	import type { Component } from './types.ts';

	let { component }: { component: Component } = $props();
	const ctx = viewContext();
	const Renderer = $derived(componentFor(component?.type));
</script>

{#if Renderer && shown(component, ctx)}
	<Renderer {component} />
{/if}
