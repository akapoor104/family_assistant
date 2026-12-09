<!--
	One input of a form or interview step. Values: text, longtext, select and
	date are strings; number, money and slider are numbers (or absent when
	empty); toggle is a boolean; upload is the file reference the server
	returned.
-->
<script lang="ts">
	import { viewContext, words } from '../context.ts';
	import type { Field, FileRef } from '../types.ts';
	import { formatSize } from '../context.ts';

	interface Props {
		field: Field;
		value: unknown;
		disabled?: boolean;
		/** This field is one the form says is missing. */
		invalid?: boolean;
		/** Id of the form's message about it, read after the field's own help. */
		problemId?: string;
	}

	let { field: f, value = $bindable(), disabled = false, invalid = false, problemId }: Props = $props();
	const ctx = viewContext();
	const id = `fa-field-${Math.random().toString(36).slice(2)}`;
	const help = $derived(f.help ? words(f, f.help, ctx) : undefined);
	const describedby = $derived(
		[help ? `${id}-help` : '', invalid && problemId ? problemId : ''].filter(Boolean).join(' ') || undefined
	);
	let uploading = $state(false);
	let uploadError = $state('');

	function setNumber(text: string) {
		value = text === '' ? undefined : Number(text);
	}

	async function upload(files: FileList | null) {
		const file = files?.[0];
		if (!file || !ctx.handlers.upload) return;
		uploading = true;
		uploadError = '';
		try {
			value = await ctx.handlers.upload(file, f);
		} catch (e) {
			uploadError = e instanceof Error && e.message ? e.message : 'The upload did not work.';
		} finally {
			uploading = false;
		}
	}
</script>

<div class="field" data-kind={f.kind}>
	{#if f.kind === 'toggle'}
		<label class="toggle" for={id}>
			<input {id} type="checkbox" role="switch" checked={value === true} {disabled} aria-describedby={describedby} onchange={(e) => (value = e.currentTarget.checked)} />
			{f.label}
		</label>
	{:else}
		<label for={id}>{f.label}{#if f.required}<span aria-hidden="true"> *</span>{/if}</label>
		{#if f.kind === 'longtext'}
			<textarea {id} rows="4" required={f.required} maxlength={f.max_length} placeholder={f.placeholder} {disabled} aria-describedby={describedby} aria-invalid={invalid ? 'true' : undefined} value={typeof value === 'string' ? value : ''} oninput={(e) => (value = e.currentTarget.value)}></textarea>
		{:else if f.kind === 'select'}
			<select {id} required={f.required} {disabled} value={typeof value === 'string' ? value : ''} onchange={(e) => (value = e.currentTarget.value)} aria-describedby={describedby} aria-invalid={invalid ? 'true' : undefined}>
				<option value="" disabled={f.required}>Choose…</option>
				{#each f.options ?? [] as o (o.value)}
					<option value={o.value}>{o.label}</option>
				{/each}
			</select>
		{:else if f.kind === 'number' || f.kind === 'money'}
			<input {id} type="number" inputmode="decimal" required={f.required} min={f.min} max={f.max} step={f.step ?? (f.kind === 'money' ? 0.01 : 'any')} placeholder={f.placeholder} {disabled} aria-describedby={describedby} aria-invalid={invalid ? 'true' : undefined} value={typeof value === 'number' ? value : ''} oninput={(e) => setNumber(e.currentTarget.value)} />
		{:else if f.kind === 'slider'}
			<div class="slider">
				<input {id} type="range" min={f.min ?? 0} max={f.max ?? 10} step={f.step ?? 1} {disabled} aria-describedby={describedby} aria-invalid={invalid ? 'true' : undefined} value={typeof value === 'number' ? value : (f.min ?? 0)} oninput={(e) => setNumber(e.currentTarget.value)} />
				<output for={id}>{typeof value === 'number' ? value : (f.min ?? 0)}</output>
			</div>
		{:else if f.kind === 'date'}
			<input {id} type="date" required={f.required} {disabled} aria-describedby={describedby} aria-invalid={invalid ? 'true' : undefined} value={typeof value === 'string' ? value : ''} oninput={(e) => (value = e.currentTarget.value || undefined)} />
		{:else if f.kind === 'upload'}
			{#if ctx.handlers.upload}
				<input {id} type="file" accept={f.accept?.join(',')} required={f.required && !value} disabled={disabled || uploading} aria-describedby={describedby} aria-invalid={invalid ? 'true' : undefined} onchange={(e) => upload(e.currentTarget.files)} />
				{#if uploading}<span class="fa-muted" role="status">Uploading…</span>{/if}
				{#if value && typeof value === 'object'}
					{@const ref = value as FileRef}
					<span class="fa-muted">{ref.name} ({formatSize(ref.size)})</span>
				{/if}
				{#if uploadError}<span class="fa-error" role="alert">{uploadError}</span>{/if}
			{:else}
				<span class="fa-muted">Uploads are not available here.</span>
			{/if}
		{:else}
			<input {id} type="text" required={f.required} maxlength={f.max_length} placeholder={f.placeholder} {disabled} aria-describedby={describedby} aria-invalid={invalid ? 'true' : undefined} value={typeof value === 'string' ? value : ''} oninput={(e) => (value = e.currentTarget.value)} />
		{/if}
	{/if}
	{#if help}<span id="{id}-help" class="fa-muted help">{help}</span>{/if}
</div>

<style>
	.field {
		display: flex;
		flex-direction: column;
		gap: calc(var(--fa-space) * 0.5);
	}
	label {
		font-weight: 600;
	}
	input:not([type='checkbox']):not([type='range']),
	select,
	textarea {
		padding: 0 var(--fa-space);
		border: 1px solid var(--fa-border);
		border-radius: var(--fa-radius);
		background: var(--fa-surface);
		color: var(--fa-text);
		max-width: 32rem;
	}
	textarea {
		padding: var(--fa-space);
	}
	.toggle {
		display: inline-flex;
		align-items: center;
		gap: var(--fa-space);
		min-height: var(--fa-touch);
	}
	.toggle input {
		width: calc(var(--fa-touch) * 0.5);
		height: calc(var(--fa-touch) * 0.5);
		min-height: 0;
		accent-color: var(--fa-accent);
	}
	.slider {
		display: flex;
		align-items: center;
		gap: var(--fa-space);
		max-width: 32rem;
	}
	.slider input {
		flex: 1;
		accent-color: var(--fa-accent);
	}
	.help {
		font-size: 0.875em;
	}
</style>
