<!--
	One plugin screen, fetched from the server and drawn by the shared
	renderer. Actions go to the server; the result decides what shows next.
	The screen reloads when the server says this member's records for the
	plugin changed, or that the plugin switched version.
-->
<script lang="ts">
	import { explain, getJson, postForm, postJson, pluginHref } from '#lib/api.ts';
	import { mode } from '#lib/mode.svelte.ts';
	import View from '#lib/view/View.svelte';
	import type { Component, Field, FileRef, Payload, ViewHandlers } from '#lib/view/types.ts';

	interface Props {
		plugin: string;
		view: string;
		params?: Payload;
		/** Opens another screen; the route passes SvelteKit's `goto`. */
		go?: (href: string) => void;
	}

	let { plugin, view, params = {}, go = (href) => (location.href = href) }: Props = $props();

	interface ViewResponse {
		version: string;
		screen: Component;
	}
	type ActionResult =
		| { ok: boolean; message?: string; view?: string; params?: Payload }
		| Component;

	let screen: Component | null = $state(null);
	let error = $state('');
	let message = $state('');
	let busy = 0;

	const base = $derived(`/api/plugins/${encodeURIComponent(plugin)}`);

	async function load() {
		const query = Object.keys(params).length
			? `?params=${encodeURIComponent(JSON.stringify(params))}`
			: '';
		try {
			const r = await getJson<ViewResponse>(`${base}/view/${encodeURIComponent(view)}${query}`);
			screen = r.screen;
			error = '';
		} catch (e) {
			screen = null;
			error = explain(e);
		}
	}

	$effect(() => {
		// Reload whenever the plugin, view or params change.
		void [plugin, view, params];
		message = '';
		load();
	});

	$effect(() => {
		if (typeof EventSource === 'undefined') return;
		const source = new EventSource('/api/stream');
		const mine = (e: MessageEvent) => {
			try {
				return JSON.parse(e.data).plugin === plugin;
			} catch {
				return false;
			}
		};
		const reload = (e: MessageEvent) => {
			if (busy === 0 && mine(e)) load();
		};
		source.addEventListener('record', reload);
		source.addEventListener('plugin', reload);
		return () => source.close();
	});

	const handlers: ViewHandlers = {
		async action(name, payload) {
			busy++;
			message = '';
			try {
				const r = await postJson<{ result: ActionResult }>(
					`${base}/action/${encodeURIComponent(name)}`,
					{ payload }
				).catch((e) => {
					throw new Error(explain(e));
				});
				const result = r.result;
				if ('type' in result && typeof result.type === 'string') {
					screen = result as Component;
					return;
				}
				const short = result as { ok: boolean; message?: string; view?: string; params?: Payload };
				if (!short.ok) throw new Error(short.message || 'That did not work.');
				message = short.message ?? '';
				if (short.view) {
					go(pluginHref(plugin, short.view, short.params));
				} else {
					await load();
				}
			} finally {
				busy--;
			}
		},
		async upload(file: File, field: Field): Promise<FileRef> {
			const form = new FormData();
			form.append('plugin', plugin);
			if (typeof field.data_class === 'string') form.append('data_class', field.data_class);
			form.append('file', file, file.name);
			try {
				return await postForm<FileRef>('/api/files', form);
			} catch (e) {
				throw new Error(explain(e));
			}
		},
		navigate(next, nextParams) {
			go(pluginHref(plugin, next, nextParams));
		}
	};
</script>

<p class="status" role="status" aria-live="polite">{message}</p>
{#if screen}
	<View view={screen} mode={mode.current} {handlers} />
{:else if error}
	<p class="error" role="alert">{error}</p>
{:else}
	<p class="muted">Loading…</p>
{/if}

<style>
	.status:empty {
		display: none;
	}
	.error {
		color: var(--fa-urgent);
	}
</style>
