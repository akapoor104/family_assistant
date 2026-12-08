<!--
	Settings card: send my tasks to my Google Calendar and Google Tasks (WP-3.3).
	Each is the member's own choice. Nothing is asked of Google until the button
	is pressed; turning one off removes what was sent. Hidden when the family
	has not set up Google at all.
-->
<script lang="ts">
	import { deleteJson, explain, getJson, postJson } from '#lib/api.ts';
	import { wording } from '#lib/people.ts';

	interface Feature {
		name: 'calendar' | 'tasks';
		connected: boolean;
		broken: boolean;
	}
	interface Status {
		available: boolean;
		can_connect: boolean;
		features: Feature[];
		last_synced_at: string | null;
		retrying: boolean;
	}

	let {
		search = typeof window === 'undefined' ? '' : window.location.search,
		go = (url: string) => window.location.assign(url)
	}: { search?: string; go?: (url: string) => void } = $props();

	const LABELS: Record<Feature['name'], { full: string; simple: string; what: string }> = {
		calendar: {
			full: 'Google Calendar',
			simple: 'Calendar',
			what: 'Tasks with a due date appear as events in your calendar.'
		},
		tasks: {
			full: 'Google Tasks',
			simple: 'To-do list',
			what: 'Tasks with a due date appear in your Google Tasks list and are ticked off when done.'
		}
	};

	let status = $state<Status | null>(null);
	let busy = $state('');
	let message = $state('');
	let error = $state('');

	function fromReturn(params: URLSearchParams): string {
		if (params.get('google') === 'connected') return 'Connected. Your tasks are being sent now.';
		switch (params.get('google_error')) {
			case null:
				return '';
			case 'cancelled':
				return 'Nothing was connected.';
			case 'expired':
				return 'That took too long, or you were signed in as someone else. Please try again.';
			default:
				return 'Google could not be connected. Please try again.';
		}
	}

	async function load() {
		try {
			status = await getJson<Status>('/api/google');
		} catch {
			// Signed out, or no Google set up: show nothing.
			status = null;
		}
	}

	$effect(() => {
		message = fromReturn(new URLSearchParams(search));
		load();
	});

	async function connect(name: Feature['name']) {
		busy = name;
		error = '';
		try {
			const { url } = await postJson<{ url: string }>('/api/google/connect', {
				features: [name]
			});
			go(url);
		} catch (e) {
			error = explain(e);
			busy = '';
		}
	}

	async function disconnect(name: Feature['name']) {
		busy = name;
		error = '';
		message = '';
		try {
			const { cleaned } = await deleteJson<{ cleaned: boolean }>(`/api/google/${name}`);
			message = cleaned
				? 'Turned off. What was sent has been removed.'
				: 'Turned off. Some items could not be removed from Google and may need deleting there.';
			await load();
		} catch (e) {
			error = explain(e);
		}
		busy = '';
	}
</script>

{#if status?.available}
	<section class="card" aria-labelledby="google-heading">
		<h2 id="google-heading">{wording('Google Calendar and Tasks', 'Google')}</h2>
		<p>
			{wording(
				'Send the tasks assigned to you to your own Google account. Private tasks only ever show as "Private reminder".',
				'Show your tasks in Google. Private ones just say "Private reminder".'
			)}
		</p>
		{#if !status.can_connect}
			<p>
				<a href="/auth/google/start">Sign in with Google</a>
				{wording('to turn this on.', 'first.')}
			</p>
		{/if}
		<ul class="plain">
			{#each status.features as f (f.name)}
				{@const label = LABELS[f.name]}
				<li>
					<strong>{wording(label.full, label.simple)}</strong>
					<span class="muted">
						{#if f.broken}
							Needs connecting again.
						{:else if f.connected}
							On.
						{:else}
							Off.
						{/if}
					</span>
					<span class="muted">{wording(label.what, '')}</span>
					{#if status.can_connect}
						{#if f.connected && !f.broken}
							<button type="button" disabled={busy !== ''} onclick={() => disconnect(f.name)}>
								Turn off {label.full}
							</button>
						{:else}
							<button type="button" disabled={busy !== ''} onclick={() => connect(f.name)}>
								{f.broken ? 'Connect again' : 'Turn on'}
								{label.full}
							</button>
						{/if}
						{#if f.broken}
							<button type="button" disabled={busy !== ''} onclick={() => disconnect(f.name)}>
								Turn off {label.full}
							</button>
						{/if}
					{/if}
				</li>
			{/each}
		</ul>
		{#if status.retrying}
			<p class="muted" role="status">Google is not answering. We will keep trying.</p>
		{/if}
		{#if message}<p role="status">{message}</p>{/if}
		{#if error}<p role="alert">{error}</p>{/if}
	</section>
{/if}
