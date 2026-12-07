<script lang="ts">
	import { goto } from '$app/navigation';
	import { page } from '$app/state';
	import PluginScreen from '#lib/components/PluginScreen.svelte';

	const params = $derived.by(() => {
		const raw = page.url.searchParams.get('params');
		if (!raw) return {};
		try {
			const v = JSON.parse(raw);
			return v && typeof v === 'object' && !Array.isArray(v) ? v : {};
		} catch {
			return {};
		}
	});
</script>

<svelte:head>
	<title>Family Assistant</title>
</svelte:head>

<PluginScreen
	plugin={page.params.plugin ?? ''}
	view={page.params.view ?? ''}
	{params}
	subject={page.url.searchParams.get('subject') ?? ''}
	go={(href) => goto(href)}
/>
