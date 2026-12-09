<!--
	One plugin screen, fetched from the server and drawn by the shared
	renderer. Actions go to the server; the result decides what shows next.
	The screen reloads when the server says this member's records for the
	plugin changed, or that the plugin switched version.
-->
<script lang="ts">
	import { ApiError, explain, getJson, postForm, postJson, pluginHref } from '#lib/api.ts';
	import { mode } from '#lib/mode.svelte.ts';
	import FeedbackStrip from '#lib/components/FeedbackStrip.svelte';
	import SummaryCard, { type Card } from '#lib/components/SummaryCard.svelte';
	import View from '#lib/view/View.svelte';
	import type { Component, Field, FileRef, Payload, ViewHandlers } from '#lib/view/types.ts';

	interface Props {
		plugin: string;
		view: string;
		params?: Payload;
		/** Whose data; the viewer's own when absent (the Family view passes another). */
		subject?: string;
		/** Opens another screen; the route passes SvelteKit's `goto`. */
		go?: (href: string) => void;
	}

	let { plugin, view, params = {}, subject = '', go = (href) => (location.href = href) }: Props = $props();

	/** Full gives `screen`; Summary gives `summary` only (WP-2.3). */
	interface ViewResponse {
		version: string;
		level?: 'full' | 'summary';
		screen?: Component;
		summary?: Card;
	}
	type ActionResult =
		| { ok: boolean; message?: string; view?: string; params?: Payload }
		| Component;

	let screen: Component | null = $state(null);
	/** Shown instead of a screen when the viewer may see the summary only. */
	let card: Card | null = $state(null);
	let error = $state('');
	/** The system paused this plugin; members see why, not data. */
	let paused = $state(false);
	let message = $state('');
	let busy = 0;

	const base = $derived(`/api/plugins/${encodeURIComponent(plugin)}`);
	const subjectQuery = $derived(subject ? `?subject=${encodeURIComponent(subject)}` : '');

	async function load() {
		const q: string[] = [];
		if (Object.keys(params).length) q.push(`params=${encodeURIComponent(JSON.stringify(params))}`);
		if (subject) q.push(`subject=${encodeURIComponent(subject)}`);
		const query = q.length ? `?${q.join('&')}` : '';
		try {
			const r = await getJson<ViewResponse>(`${base}/view/${encodeURIComponent(view)}${query}`);
			screen = r.level === 'summary' ? null : (r.screen ?? null);
			card = r.level === 'summary' ? (r.summary ?? null) : null;
			error = '';
			paused = false;
		} catch (e) {
			screen = null;
			card = null;
			paused = e instanceof ApiError && e.code === 'plugin_suspended';
			error = paused ? '' : explain(e);
		}
	}

	$effect(() => {
		// Reload whenever the plugin, view or params change.
		void [plugin, view, params, subject];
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
		source.addEventListener('plugin_state', reload);
		return () => source.close();
	});

	const handlers: ViewHandlers = {
		async action(name, payload) {
			busy++;
			message = '';
			try {
				const r = await postJson<{ result: ActionResult }>(
					`${base}/action/${encodeURIComponent(name)}${subjectQuery}`,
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
					go(pluginHref(plugin, short.view, short.params, subject));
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
			go(pluginHref(plugin, next, nextParams, subject));
		}
	};
</script>

<p class="status" role="status" aria-live="polite">{message}</p>
{#if screen}
	<View view={screen} mode={mode.current} {handlers} />
	<!-- Only Full gives a screen, so only Full gets the strip (WP-6.7). -->
	<FeedbackStrip {plugin} {view} {subject} />
{:else if card}
	<SummaryCard {card} label="Summary" />
{:else if paused}
	<section class="paused card" role="status" aria-labelledby="paused-heading">
		<h2 id="paused-heading">Paused by the system</h2>
		<p>
			This stopped working several times in a row, so it has been switched off for now. Your
			information is safe. An admin has been told and will turn it back on.
		</p>
	</section>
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
	.paused {
		border-left: calc(var(--fa-space) / 2) solid var(--fa-urgent);
	}
</style>
