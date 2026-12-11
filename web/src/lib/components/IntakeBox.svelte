<!--
	The intake box (ARCHITECTURE 5.4). The member types a sentence; the server
	picks a plugin, which answers with a confirm card, one question, or nothing
	(then a plain task is offered). Nothing is saved until the member confirms.
	The confirm card is drawn by the shared renderer and its button runs the
	plugin action through the ordinary action route. The words come from the
	mode's tokens.
-->
<script lang="ts">
	import { onDestroy, onMount } from 'svelte';
	import { explain, postJson } from '#lib/api.ts';
	import { sendIntake, type IntakeResult, type TaskOffer } from '#lib/intake.ts';
	import { mode } from '#lib/mode.svelte.ts';
	import { TOKENS } from '#lib/modes.ts';
	import { createTask } from '#lib/tasks.ts';
	import { MAX_SECONDS, canRecord, pickMimeType, transcribe, voiceAvailable, voiceProblem } from '#lib/voice.ts';
	import View from '#lib/view/View.svelte';
	import type { Component, Payload, ViewHandlers } from '#lib/view/types.ts';

	const tokens = $derived(TOKENS[mode.current]);

	let text = $state('');
	/** The text of the intake in progress; follow-up answers go with it. */
	let original = $state('');
	let answer = $state('');
	let result: IntakeResult | null = $state(null);
	let busy = $state(false);
	let error = $state('');
	let done = $state('');

	// Voice: the recording is sent to the home server, and the transcript is put
	// in the box for the member to read and send (nothing is sent by itself).
	let voiceOn = $state(false);
	let phase: 'idle' | 'recording' | 'working' = $state('idle');
	let seconds = $state(0);
	let recorder: MediaRecorder | null = null;
	let stream: MediaStream | null = null;
	let timer: ReturnType<typeof setInterval> | undefined;
	let textInput: HTMLInputElement | undefined = $state();

	onMount(async () => {
		if (canRecord()) voiceOn = await voiceAvailable();
	});
	onDestroy(() => release());

	function release() {
		clearInterval(timer);
		timer = undefined;
		stream?.getTracks().forEach((t) => t.stop());
		stream = null;
		recorder = null;
	}

	async function startRecording() {
		if (phase !== 'idle' || busy) return;
		error = '';
		done = '';
		const type = pickMimeType();
		if (!type) return;
		try {
			stream = await navigator.mediaDevices.getUserMedia({ audio: true });
		} catch {
			error = 'The microphone could not be used. Please allow it for this site, or type instead.';
			return;
		}
		const chunks: Blob[] = [];
		const r = new MediaRecorder(stream, { mimeType: type });
		recorder = r;
		r.ondataavailable = (e: BlobEvent) => {
			if (e.data && e.data.size > 0) chunks.push(e.data);
		};
		r.onstop = () => {
			const kind = r.mimeType || type;
			release();
			void upload(new Blob(chunks, { type: kind }));
		};
		seconds = 0;
		phase = 'recording';
		r.start();
		timer = setInterval(() => {
			seconds += 1;
			if (seconds >= MAX_SECONDS) stopRecording();
		}, 1000);
	}

	function stopRecording() {
		clearInterval(timer);
		timer = undefined;
		if (recorder && recorder.state !== 'inactive') recorder.stop();
	}

	async function upload(audio: Blob) {
		phase = 'working';
		try {
			if (audio.size === 0) throw new Error('empty');
			const { text: heard } = await transcribe(audio);
			if (heard.trim()) {
				text = heard.trim().slice(0, 500);
				if (result) reset();
				textInput?.focus();
			} else {
				error = 'I did not catch that. Please try again, or type it.';
			}
		} catch (e) {
			error = voiceProblem(e, tokens.voice.failed);
		} finally {
			phase = 'idle';
		}
	}

	function reset() {
		result = null;
		answer = '';
		error = '';
	}

	async function submit(event: Event) {
		event.preventDefault();
		const t = text.trim();
		if (!t || busy) return;
		original = t;
		done = '';
		await run(() => sendIntake(t));
	}

	async function reply(value: string) {
		const r = result;
		const a = value.trim();
		if (r?.kind !== 'ask' || !a || busy) return;
		answer = '';
		await run(() => sendIntake(original, { plugin: r.plugin, answer: a, round: r.round }));
	}

	async function run(call: () => Promise<IntakeResult>) {
		busy = true;
		error = '';
		try {
			result = await call();
		} catch (e) {
			result = null;
			error = explain(e);
		} finally {
			busy = false;
		}
	}

	/** The card's button: the plugin action, checked by the server as any other. */
	function handlersFor(r: Extract<IntakeResult, { kind: 'confirm' }>): ViewHandlers {
		const query = r.subject ? `?subject=${encodeURIComponent(r.subject)}` : '';
		return {
			async action(name: string, payload: Payload) {
				await postJson(
					`/api/plugins/${encodeURIComponent(r.plugin)}/action/${encodeURIComponent(name)}${query}`,
					{ payload }
				).catch((e) => {
					throw new Error(explain(e));
				});
				finish('Saved.');
			},
			navigate() {}
		};
	}

	function finish(message: string) {
		done = message;
		text = '';
		original = '';
		reset();
	}

	/** `2027-01-14` as "Thursday 14 January 2027", read as a calendar date. */
	function dueLabel(due: string): string {
		const [y, m, d] = due.split('-').map(Number);
		return new Date(Date.UTC(y, m - 1, d)).toLocaleDateString('en-GB', {
			timeZone: 'UTC',
			weekday: 'long',
			day: 'numeric',
			month: 'long',
			year: 'numeric'
		});
	}

	async function keepTask(offer: TaskOffer) {
		busy = true;
		error = '';
		try {
			await createTask({
				title: offer.title,
				data_class: offer.data_class,
				...(offer.public_title ? { public_title: offer.public_title } : {}),
				...(offer.due ? { due: offer.due } : {})
			});
			finish('Saved as a task.');
		} catch (e) {
			error = explain(e);
		} finally {
			busy = false;
		}
	}
</script>

{#if !tokens.readOnly}
	<section class="intake" aria-label="Intake">
		<form onsubmit={submit}>
			<label class="fa-visually-hidden" for="intake-text">Add something</label>
			<input
				id="intake-text"
				type="text"
				autocomplete="off"
				maxlength="500"
				placeholder={tokens.intake.placeholder}
				bind:this={textInput}
				bind:value={text}
				aria-invalid={error ? 'true' : undefined}
				aria-describedby={error ? 'intake-problem' : undefined}
				oninput={() => {
					done = '';
					if (result) reset();
				}}
			/>
			{#if voiceOn && tokens.voice.start}
				{#if phase === 'recording'}
					<button type="button" class="record" onclick={stopRecording}>{tokens.voice.stop}</button>
				{:else}
					<button type="button" class="mic" disabled={busy || phase === 'working'} onclick={startRecording}>
						{tokens.voice.start}
					</button>
				{/if}
			{/if}
			<button type="submit" class="primary" disabled={busy || !text.trim()}>{tokens.intake.send}</button>
		</form>
		{#if phase === 'recording'}
			<p class="status" role="status">{tokens.voice.recording} <span aria-hidden="true">({seconds} of {MAX_SECONDS} seconds)</span></p>
		{:else if phase === 'working'}
			<p class="status" role="status">{tokens.voice.working}</p>
		{/if}

		{#if error}<p class="problem" id="intake-problem" role="alert">{error}</p>{/if}
		{#if done}<p class="done" role="status">{done}</p>{/if}
		<!-- Said aloud when a card or question appears below (nothing else moves focus there). -->
		<p class="fa-visually-hidden" aria-live="polite">
			{#if result?.kind === 'confirm'}Please check this before it is saved.{:else if result?.kind === 'ask'}There is a question for you.{:else if result?.kind === 'task'}Choose what to do with this.{/if}
		</p>

		{#if result?.kind === 'confirm'}
			<div class="result">
				<View view={result.card as Component} mode={mode.current} handlers={handlersFor(result)} />
				<button type="button" class="secondary" onclick={reset}>{tokens.intake.skip}</button>
			</div>
		{:else if result?.kind === 'ask'}
			<div class="result" role="group" aria-label={tokens.intake.ask}>
				<p class="question">{result.ask}</p>
				{#if result.options.length}
					<div class="chips">
						{#each result.options as option (option)}
							<button type="button" class="chip" disabled={busy} onclick={() => reply(option)}>{option}</button>
						{/each}
					</div>
				{/if}
				<form
					onsubmit={(e) => {
						e.preventDefault();
						reply(answer);
					}}
				>
					<label class="fa-visually-hidden" for="intake-answer">Your answer</label>
					<input id="intake-answer" type="text" autocomplete="off" maxlength="200" bind:value={answer} />
					<button type="submit" class="primary" disabled={busy || !answer.trim()}>{tokens.intake.send}</button>
				</form>
				<button type="button" class="secondary" onclick={reset}>{tokens.intake.skip}</button>
			</div>
		{:else if result?.kind === 'task'}
			<div class="result">
				<p class="question">No helper took this. Save it as a task?</p>
				<p class="offer"><strong>{result.task.title}</strong></p>
				{#if result.task.due}
					<p class="offer">Due {dueLabel(result.task.due)}</p>
				{/if}
				<div class="buttons">
					<button type="button" class="primary" disabled={busy} onclick={() => keepTask((result as { task: TaskOffer }).task)}>
						{tokens.intake.keep}
					</button>
					<button type="button" class="secondary" onclick={reset}>{tokens.intake.skip}</button>
				</div>
			</div>
		{/if}
	</section>
{/if}

<style>
	.intake {
		max-width: 60rem;
		margin: 0 auto;
		padding: var(--fa-space) calc(var(--fa-space) * 2) 0;
	}
	form {
		display: flex;
		flex-wrap: wrap;
		gap: var(--fa-space);
	}
	input {
		/* Grows to fill the row; on a narrow screen the buttons wrap below. */
		flex: 1 1 12rem;
		min-width: 0;
		min-height: var(--fa-touch);
		padding: 0 var(--fa-space);
		border: 1px solid var(--fa-border);
		border-radius: var(--fa-radius);
		background: var(--fa-surface);
		color: var(--fa-text);
		font-size: 1rem;
	}
	button {
		min-height: var(--fa-touch);
		min-width: var(--fa-touch);
		padding: 0 calc(var(--fa-space) * 2);
		border-radius: var(--fa-radius);
		border: 1px solid var(--fa-border);
		background: var(--fa-surface);
		color: var(--fa-text);
		font-size: 1rem;
		cursor: pointer;
	}
	button.primary {
		background: var(--fa-accent);
		border-color: var(--fa-accent);
		color: var(--fa-on-accent);
	}
	button.record {
		background: var(--fa-urgent);
		border-color: var(--fa-urgent);
		color: var(--fa-on-accent);
	}
	.status {
		margin: var(--fa-space) 0 0;
	}
	button:disabled {
		opacity: 0.6;
		cursor: default;
	}
	.result {
		margin-top: var(--fa-space);
		display: grid;
		gap: var(--fa-space);
	}
	.question {
		margin: 0;
		font-weight: 600;
	}
	.offer {
		margin: 0;
	}
	.chips,
	.buttons {
		display: flex;
		flex-wrap: wrap;
		gap: var(--fa-space);
	}
	.chip {
		border-radius: 999px;
	}
	.problem {
		color: var(--fa-urgent);
		margin: var(--fa-space) 0 0;
	}
	.done {
		color: var(--fa-ok);
		margin: var(--fa-space) 0 0;
	}
	.fa-visually-hidden {
		position: absolute;
		width: 1px;
		height: 1px;
		overflow: hidden;
		clip: rect(0 0 0 0);
		white-space: nowrap;
	}
</style>
