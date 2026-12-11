<!--
	Notification preferences: which outside channels each severity uses, quiet
	hours, the daily email digest, and web push on this browser. The inbox
	always gets every item. Sensitive items go to email and push only under a
	generic title (the server decides; nothing here can change that). A shared
	device is never offered push, so it holds no notification content.
-->
<script lang="ts">
	import { ApiError, explain, getJson, getMe, postJson, putJson } from '#lib/api.ts';
	import {
		SEVERITIES,
		keyBytes,
		type Channel,
		type NotifyPrefs,
		type PrefsResponse,
		type PushInfo
	} from '#lib/notify.ts';
	import { wording } from '#lib/people.ts';

	let prefs: NotifyPrefs | null = $state(null);
	let available = $state({ email: false, push: false });
	let hasEmail = $state(false);
	let push: PushInfo | null = $state(null);
	let shared = $state(false);
	let subscribed = $state(false);
	let error = $state('');
	let saved = $state(false);
	let busy = $state(false);
	let hidden = $state(false);

	const supported = $derived(
		typeof navigator !== 'undefined' &&
			'serviceWorker' in navigator &&
			typeof window !== 'undefined' &&
			'PushManager' in window
	);

	async function currentSubscription(): Promise<PushSubscription | null> {
		if (!supported) return null;
		try {
			const reg = await navigator.serviceWorker.getRegistration('/sw.js');
			return (await reg?.pushManager.getSubscription()) ?? null;
		} catch {
			return null;
		}
	}

	async function load() {
		try {
			const r = await getJson<PrefsResponse>('/api/notifications/preferences');
			const isShared = !!(await getMe()).shared_device;
			let info: PushInfo | null = null;
			let sub: PushSubscription | null = null;
			if (r.channels.push && !isShared) {
				info = await getJson<PushInfo>('/api/notifications/push');
				sub = await currentSubscription();
			}
			// Everything is assigned together so the form never shows half-loaded.
			available = r.channels;
			hasEmail = r.has_email_address;
			shared = isShared;
			push = info;
			subscribed = !!sub && !!info && info.devices.length > 0;
			prefs = r.preferences;
		} catch (e) {
			if (e instanceof ApiError && (e.status === 401 || e.status === 503)) hidden = true;
			else error = explain(e);
		}
	}

	$effect(() => {
		load();
	});

	function toggle(sev: string, ch: Channel, on: boolean) {
		if (!prefs) return;
		const key = sev as keyof NotifyPrefs['channels'];
		const rest = prefs.channels[key].filter((c) => c !== ch);
		prefs.channels[key] = on ? [...rest, ch] : rest;
		saved = false;
	}

	async function save(event: Event) {
		event.preventDefault();
		if (!prefs) return;
		busy = true;
		error = '';
		try {
			prefs = await putJson<NotifyPrefs>('/api/notifications/preferences', prefs);
			saved = true;
		} catch (e) {
			error = explain(e);
		} finally {
			busy = false;
		}
	}

	async function enablePush() {
		if (!push?.public_key) return;
		busy = true;
		error = '';
		try {
			const permission = await Notification.requestPermission();
			if (permission !== 'granted') {
				error = 'Notifications are blocked in this browser. Allow them in the browser settings.';
				return;
			}
			const reg = await navigator.serviceWorker.register('/sw.js');
			await navigator.serviceWorker.ready;
			const sub = await reg.pushManager.subscribe({
				userVisibleOnly: true,
				applicationServerKey: keyBytes(push.public_key)
			});
			const json = sub.toJSON();
			await postJson('/api/notifications/push/subscriptions', {
				endpoint: json.endpoint,
				keys: json.keys,
				label: 'This browser'
			});
			subscribed = true;
			push = await getJson<PushInfo>('/api/notifications/push');
		} catch (e) {
			error = explain(e);
		} finally {
			busy = false;
		}
	}

	async function disablePush() {
		busy = true;
		error = '';
		try {
			const sub = await currentSubscription();
			if (sub) {
				await postJson('/api/notifications/push/unsubscribe', { endpoint: sub.endpoint });
				await sub.unsubscribe();
			}
			subscribed = false;
			push = await getJson<PushInfo>('/api/notifications/push');
		} catch (e) {
			error = explain(e);
		} finally {
			busy = false;
		}
	}
</script>

{#if !hidden}
	<section class="card" aria-labelledby="notify-heading">
		<h2 id="notify-heading">{wording('Notifications', 'Alerts')}</h2>
		<p class="muted">
			{wording(
				'Everything always appears in your inbox. Choose what also reaches you by email or push. Private items such as money and health are sent only as a short reminder with no details.',
				'Everything shows in your inbox. Private things never show details outside the app.'
			)}
		</p>
		{#if error}<p class="error" role="alert">{error}</p>{/if}

		{#if prefs}
			<form onsubmit={save}>
				<table>
					<caption class="sr">Where each kind of notification goes</caption>
					<thead>
						<tr>
							<th scope="col">Kind</th>
							<th scope="col">Email</th>
							<th scope="col">Push</th>
						</tr>
					</thead>
					<tbody>
						{#each SEVERITIES as s (s.id)}
							<tr>
								<th scope="row">{wording(s.label, s.simple)}</th>
								{#each ['email', 'push'] as const as ch (ch)}
									<td>
										<!-- The whole cell is the target (44 px or the mode's size). -->
										<label class="cell">
											<input
												type="checkbox"
												aria-label={`${s.label} by ${ch}`}
												checked={prefs.channels[s.id].includes(ch)}
												disabled={!available[ch] || (ch === 'email' && !hasEmail)}
												onchange={(e) => toggle(s.id, ch, e.currentTarget.checked)}
											/>
										</label>
									</td>
								{/each}
							</tr>
						{/each}
					</tbody>
				</table>
				{#if !available.email}
					<p class="muted">Email is not set up on this server.</p>
				{:else if !hasEmail}
					<p class="muted">You have no email address on file.</p>
				{/if}

				<fieldset>
					<legend>{wording('Quiet hours', 'Quiet time')}</legend>
					<label class="check">
						<input
							type="checkbox"
							bind:checked={prefs.quiet_hours.enabled}
							onchange={() => (saved = false)}
						/>
						{wording('Hold email and push during quiet hours', 'No alerts at night')}
					</label>
					{#if prefs.quiet_hours.enabled}
						<label>
							From
							<input type="time" bind:value={prefs.quiet_hours.start} required />
						</label>
						<label>
							Until
							<input type="time" bind:value={prefs.quiet_hours.end} required />
						</label>
						<label class="check">
							<input type="checkbox" bind:checked={prefs.quiet_hours.urgent_breaks_through} />
							Let urgent items through
						</label>
					{/if}
				</fieldset>

				<fieldset>
					<legend>{wording('Daily digest', 'Daily summary')}</legend>
					<label class="check">
						<input type="checkbox" bind:checked={prefs.digest.enabled} />
						{wording(
							'Send non-urgent email as one message a day',
							'One email a day instead of many'
						)}
					</label>
					{#if prefs.digest.enabled}
						<label>
							Send at
							<input type="time" bind:value={prefs.digest.time} required />
						</label>
					{/if}
				</fieldset>

				<button type="submit" disabled={busy}>Save</button>
				{#if saved}<span role="status">Saved.</span>{/if}
			</form>

			{#if available.push}
				<h3>{wording('Push on this browser', 'Alerts on this device')}</h3>
				{#if shared}
					<p class="muted">
						This is a shared device, so it does not receive push notifications.
					</p>
				{:else if !supported}
					<p class="muted">This browser cannot receive push notifications.</p>
				{:else if subscribed}
					<p>Push is on for this browser.</p>
					<button type="button" disabled={busy} onclick={disablePush}>Turn off push</button>
				{:else}
					<button type="button" disabled={busy} onclick={enablePush}>Turn on push</button>
				{/if}
				{#if push && push.devices.length > 0}
					<p class="muted">
						Registered: {push.devices.map((d) => d.label).join(', ')}
					</p>
				{/if}
			{/if}
		{:else if !error}
			<p class="muted">Loading…</p>
		{/if}
	</section>
{/if}

<style>
	form {
		display: grid;
		gap: var(--fa-space);
		justify-items: start;
	}

	table {
		border-collapse: collapse;
	}

	th,
	td {
		text-align: left;
		padding: calc(var(--fa-space) / 2) var(--fa-space);
		border-bottom: 1px solid var(--fa-border);
	}

	label.cell {
		display: flex;
		align-items: center;
		justify-content: center;
		min-width: var(--fa-touch);
		min-height: var(--fa-touch);
		cursor: pointer;
	}

	td input {
		width: 1.25em;
		height: 1.25em;
		min-height: auto;
	}

	.sr {
		position: absolute;
		left: -9999px;
	}

	fieldset {
		display: grid;
		gap: var(--fa-space);
		justify-items: start;
		border: 1px solid var(--fa-border);
		border-radius: var(--fa-radius);
	}

	label {
		display: grid;
		gap: calc(var(--fa-space) / 2);
	}

	label.check {
		display: flex;
		align-items: center;
		gap: var(--fa-space);
		min-height: var(--fa-touch);
	}

	label.check input {
		min-height: auto;
		width: 1.25em;
		height: 1.25em;
	}

	.error {
		color: var(--fa-urgent);
	}

	h3 {
		margin: calc(var(--fa-space) * 2) 0 0;
	}

	button,
	input {
		border-radius: var(--fa-radius);
	}
</style>
