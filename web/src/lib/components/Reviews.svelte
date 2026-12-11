<!--
	Reviews: a monthly, quarterly or annual review for yourself, another member
	you may see, or the whole family. The server decides what each plugin shows
	(DESIGN_SPEC section 5): a full section, a summary line, or nothing. This
	screen only lays out what it is given. Kid mode shows no money figures
	(`showMoney`), even if the server sent some.
-->
<script lang="ts">
	import { explain, getJson } from '#lib/api.ts';
	import SummaryCard, { type Card } from '#lib/components/SummaryCard.svelte';
	import { mode } from '#lib/mode.svelte.ts';
	import { wording } from '#lib/people.ts';

	interface Section {
		title: string;
		highlights: string[];
		numbers: { label: string; value: string }[];
		next_steps: string[];
	}

	interface Entry {
		subject: string;
		subject_kind: 'member' | 'household';
		subject_name: string;
		plugin: string;
		plugin_name: string;
		family: string;
		level: 'summary' | 'full';
		section?: Section;
		summary?: Card;
	}

	interface Review {
		period: string;
		label: string;
		subject: string;
		subject_name: string;
		entries: Entry[];
	}

	interface Choice {
		id: string;
		label: string;
	}

	interface Periods {
		periods: Record<'month' | 'quarter' | 'year', Choice[]>;
		subjects: { id: string; name: string; kind: 'self' | 'member' | 'family' }[];
	}

	const KINDS = [
		{ id: 'month', label: 'Month' },
		{ id: 'quarter', label: 'Quarter' },
		{ id: 'year', label: 'Year' }
	] as const;

	let options = $state<Periods | null>(null);
	let kind: 'month' | 'quarter' | 'year' = $state('month');
	let period = $state('');
	let subject = $state('');
	let review = $state<Review | null>(null);
	let error = $state('');
	let loading = $state(false);

	$effect(() => {
		getJson<Periods>('/api/reviews/periods')
			.then((o) => {
				options = o;
				// The latest finished month is the most useful first look.
				period = (o.periods.month[1] ?? o.periods.month[0])?.id ?? '';
				subject = o.subjects[0]?.id ?? '';
			})
			.catch((e) => (error = explain(e)));
	});

	const choices = $derived(options?.periods[kind] ?? []);

	function pickKind(next: typeof kind) {
		kind = next;
		const list = options?.periods[next] ?? [];
		// Same idea as the first load: the latest finished period, if any.
		period = (list[1] ?? list[0])?.id ?? '';
	}

	let seq = 0;
	$effect(() => {
		const p = period;
		const s = subject;
		if (!p || !s) return;
		const mine = ++seq;
		loading = true;
		error = '';
		getJson<Review>(`/api/reviews?period=${encodeURIComponent(p)}&subject=${encodeURIComponent(s)}`)
			.then((r) => {
				if (mine === seq) review = r;
			})
			.catch((e) => {
				if (mine === seq) {
					review = null;
					error = explain(e);
				}
			})
			.finally(() => {
				if (mine === seq) loading = false;
			});
	});

	interface Group {
		id: string;
		name: string;
		kind: string;
		entries: Entry[];
	}

	const groups = $derived.by(() => {
		const by = new Map<string, Group>();
		for (const e of review?.entries ?? []) {
			if (!mode.tokens.showMoney && e.family === 'money' && e.section) continue;
			let g = by.get(e.subject);
			if (!g) {
				g = { id: e.subject, name: e.subject_name, kind: e.subject_kind, entries: [] };
				by.set(e.subject, g);
			}
			g.entries.push(e);
		}
		return [...by.values()];
	});
</script>

<h1>{wording('Reviews', 'My reviews')}</h1>
<p class="muted">
	{wording(
		'A look back at a month, a quarter or a year. You see only what each person has chosen to share with you.',
		'A look back. You see what your family shares.'
	)}
</p>

{#if error}<p class="error" role="alert">{error}</p>{/if}

{#if options}
	<form class="pickers" onsubmit={(e) => e.preventDefault()}>
		<fieldset>
			<legend>Length</legend>
			<div class="kinds">
				{#each KINDS as k (k.id)}
					<label class="kind">
						<input
							type="radio"
							name="kind"
							value={k.id}
							checked={kind === k.id}
							onchange={() => pickKind(k.id)}
						/>
						{k.label}
					</label>
				{/each}
			</div>
		</fieldset>
		<label>
			Period
			<select bind:value={period}>
				{#each choices as c (c.id)}
					<option value={c.id}>{c.label}</option>
				{/each}
			</select>
		</label>
		<label>
			Whose review
			<select bind:value={subject}>
				{#each options.subjects as s (s.id)}
					<option value={s.id}>
						{s.kind === 'self' ? `${s.name} (me)` : s.kind === 'family' ? 'The whole family' : s.name}
					</option>
				{/each}
			</select>
		</label>
	</form>
{/if}

{#if loading}
	<p class="muted" role="status">Loading…</p>
{:else if review}
	<h2 class="period">{review.subject === 'family' ? 'Family' : review.subject_name}, {review.label}</h2>
	{#if groups.length === 0}
		<section class="card">
			<p>
				{wording(
					'Nothing to show for this period. Either there was nothing to report, or nothing is shared with you.',
					'Nothing to show for this one.'
				)}
			</p>
		</section>
	{/if}
	{#each groups as g (g.id)}
		<section class="group" aria-labelledby="rev-{g.id}">
			{#if review.subject === 'family' || g.kind === 'household'}
				<h2 id="rev-{g.id}">
					{g.name}
					{#if g.kind === 'household'}<span class="muted tag">household</span>{/if}
				</h2>
			{:else}
				<h2 id="rev-{g.id}" class="visually-hidden">{g.name}</h2>
			{/if}
			<div class="cards">
				{#each g.entries as e (e.plugin)}
					{#if e.section}
						<article class="card section" aria-label={`${e.plugin_name}, ${g.name}`}>
							<h3>{e.plugin_name}</h3>
							{#if e.section.highlights.length}
								<ul class="highlights">
									{#each e.section.highlights as h (h)}<li>{h}</li>{/each}
								</ul>
							{/if}
							{#if e.section.numbers.length}
								<dl>
									{#each e.section.numbers as n (n.label)}
										<dt>{n.label}</dt>
										<dd>{n.value}</dd>
									{/each}
								</dl>
							{/if}
							{#if e.section.next_steps.length}
								<h4>{wording('Next steps', 'What next')}</h4>
								<ul class="steps">
									{#each e.section.next_steps as s (s)}<li>{s}</li>{/each}
								</ul>
							{/if}
						</article>
					{:else if e.summary}
						<SummaryCard
							card={e.summary}
							label={`${e.plugin_name}, ${g.name}, summary only`}
							title={e.plugin_name}
						/>
					{/if}
				{/each}
			</div>
		</section>
	{/each}
{/if}

<style>
	.pickers {
		display: flex;
		flex-wrap: wrap;
		gap: calc(var(--fa-space) * 2);
		align-items: end;
		margin-bottom: calc(var(--fa-space) * 3);
	}
	fieldset {
		border: 0;
		padding: 0;
		margin: 0;
	}
	.kinds {
		display: flex;
		flex-wrap: wrap;
		gap: var(--fa-space);
	}
	.kind {
		display: inline-flex;
		align-items: center;
		gap: var(--fa-space);
		min-height: var(--fa-touch);
	}
	label {
		display: grid;
		gap: calc(var(--fa-space) * 0.5);
	}
	.kind {
		display: inline-flex;
	}
	select {
		min-height: var(--fa-touch);
	}
	.group {
		margin-bottom: calc(var(--fa-space) * 3);
	}
	.cards {
		display: grid;
		grid-template-columns: repeat(auto-fill, minmax(min(18rem, 100%), 1fr));
		gap: calc(var(--fa-space) * 2);
	}
	.section h3,
	.section h4 {
		margin: 0 0 var(--fa-space);
	}
	.highlights,
	.steps {
		margin: 0 0 var(--fa-space);
		padding-left: calc(var(--fa-space) * 2.5);
	}
	.tag {
		font-size: 0.8em;
		font-weight: normal;
	}
	.error {
		color: var(--fa-urgent);
	}
	.visually-hidden {
		position: absolute;
		width: 1px;
		height: 1px;
		overflow: hidden;
		clip-path: inset(50%);
	}
</style>
