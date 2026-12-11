<!--
	AI budget (admins): what the online AI steps cost this month against the
	family's cap, the research share, optional per-plugin caps, and whether
	the price list has been reviewed. Prices come from a data pack; until a
	person has reviewed it, online AI stays off. The local model costs
	nothing and is never limited here. Shows nothing for anyone but an admin.
-->
<script lang="ts">
	import { explain, getJson, getMe, putJson } from '#lib/api.ts';

	interface Budget {
		month: string;
		state: 'ok' | 'warning' | 'stopped';
		percent: number;
		caps: {
			family_usd: number;
			research_usd: number;
			research_daily_limit: number;
			plugins: Record<string, number>;
		};
		defaults: { family_usd: number; research_usd: number; research_daily_limit: number };
		spent: {
			total_usd: number;
			research_usd: number;
			by_plugin: { plugin: string; calls: number; usd: number; research_usd: number }[];
		};
		pricing: {
			state: 'reviewed' | 'unreviewed';
			reviewer: string | null;
			reviewed_on: string | null;
			checked_on: string;
			sources: string[];
			models: string[];
		};
		steps: { step: string; model: string; priced: boolean }[];
		hosted: { available: boolean; reason: string | null };
		cache_entries: number;
	}

	let admin = $state(false);
	let budget = $state<Budget | null>(null);
	let error = $state('');
	let message = $state('');
	let busy = $state(false);

	// The form's fields, as text so a half-typed number is not rewritten.
	let family = $state('');
	let research = $state('');
	let daily = $state('');
	let rows = $state<{ plugin: string; usd: string }[]>([]);

	const money = (v: number) => `$${v.toFixed(2)}`;

	const REASONS: Record<string, string> = {
		not_configured: 'No online AI step is set up. Only the home server’s own model is used.',
		pricing_unreviewed:
			'Online AI is off until someone has checked the price list against the vendors’ pages (see below).',
		no_price:
			'Online AI is off: a model in use has no price in the price list, so its cost cannot be counted.',
		monthly_cap: 'This month’s budget is used up. Online AI is off until next month.'
	};

	function fill(b: Budget) {
		family = String(b.caps.family_usd);
		research = String(b.caps.research_usd);
		daily = String(b.caps.research_daily_limit);
		rows = Object.entries(b.caps.plugins).map(([plugin, usd]) => ({ plugin, usd: String(usd) }));
	}

	async function load() {
		try {
			const me = await getMe();
			admin = me.member.role === 'admin';
			if (!admin) return;
			budget = await getJson<Budget>('/api/admin/ai/budget');
			fill(budget);
		} catch (e) {
			error = explain(e);
		}
	}

	$effect(() => {
		load();
	});

	function number(text: string): number | null {
		const v = Number(text.trim());
		return text.trim() !== '' && Number.isFinite(v) && v >= 0 ? v : null;
	}

	async function save(event: Event) {
		event.preventDefault();
		error = '';
		message = '';
		const f = number(family);
		const r = number(research);
		const d = number(daily);
		if (f === null || r === null || d === null || !Number.isInteger(d)) {
			error = 'Please enter the amounts as numbers, and the daily limit as a whole number.';
			return;
		}
		if (r > f) {
			error = 'The research share cannot be more than the whole budget.';
			return;
		}
		const plugins: Record<string, number> = {};
		for (const row of rows) {
			const name = row.plugin.trim();
			if (!name && !row.usd.trim()) continue;
			const v = number(row.usd);
			if (!name || v === null) {
				error = 'Each plugin limit needs a plugin name and an amount.';
				return;
			}
			if (v > f) {
				error = 'A plugin’s limit cannot be more than the whole budget.';
				return;
			}
			plugins[name] = v;
		}
		busy = true;
		try {
			budget = await putJson<Budget>('/api/admin/ai/budget', {
				family_usd: f,
				research_usd: r,
				research_daily_limit: d,
				plugins
			});
			fill(budget);
			message = 'Saved.';
		} catch (e) {
			error = explain(e);
		}
		busy = false;
	}

	const addRow = () => (rows = [...rows, { plugin: '', usd: '' }]);
	const removeRow = (i: number) => (rows = rows.filter((_, j) => j !== i));
</script>

{#if admin}
	<section class="card" aria-labelledby="ai-budget-heading">
		<h2 id="ai-budget-heading">AI budget</h2>
		{#if error}<p class="error" role="alert">{error}</p>{/if}
		{#if budget === null}
			{#if !error}<p class="muted">Loading…</p>{/if}
		{:else}
			<p>
				This month ({budget.month}): <strong>{money(budget.spent.total_usd)}</strong> of
				{money(budget.caps.family_usd)}
				<span class="muted">({budget.percent}%)</span>
			</p>
			<progress
				max={budget.caps.family_usd || 1}
				value={Math.min(budget.spent.total_usd, budget.caps.family_usd || 1)}
				aria-label="Budget used this month"
			></progress>
			{#if budget.state === 'warning'}
				<p role="status">Most of this month’s budget is used. Admins were told.</p>
			{:else if budget.state === 'stopped'}
				<p role="alert">This month’s budget is used up.</p>
			{/if}
			<p class="muted">
				Research: {money(budget.spent.research_usd)} of {money(budget.caps.research_usd)}. The
				home server’s own model costs nothing and is never limited.
			</p>
			{#if budget.hosted.reason}
				<p role="status" data-testid="ai-reason">{REASONS[budget.hosted.reason] ?? budget.hosted.reason}</p>
			{/if}

			<h3>Spending by plugin</h3>
			{#if budget.spent.by_plugin.length === 0}
				<p class="muted">Nothing spent yet this month.</p>
			{:else}
				<ul>
					{#each budget.spent.by_plugin as p (p.plugin)}
						<li>
							{p.plugin}: {money(p.usd)}
							<span class="muted">
								({p.calls} call{p.calls === 1 ? '' : 's'}{p.research_usd > 0
									? `, ${money(p.research_usd)} research`
									: ''})
							</span>
						</li>
					{/each}
				</ul>
			{/if}

			<h3>Price list</h3>
			{#if budget.pricing.state === 'reviewed'}
				<p>
					Reviewed by {budget.pricing.reviewer}{budget.pricing.reviewed_on
						? ` on ${budget.pricing.reviewed_on}`
						: ''}. Prices read from the vendors’ pages on {budget.pricing.checked_on}.
				</p>
			{:else}
				<p role="status">
					Not reviewed yet. The prices were read from the vendors’ pages on {budget.pricing
						.checked_on}, but nobody has checked them. Check each against its page, put your name
					in the file’s <code>reviewer</code> line, and point <code>FA_AI_PRICING_FILE</code> at it
					(see <code>deploy/README.md</code>).
				</p>
			{/if}
			<ul>
				{#each budget.pricing.sources as url (url)}
					<li><a class="source" href={url} rel="noreferrer">{url}</a></li>
				{/each}
			</ul>
			{#if budget.steps.length > 0}
				<ul>
					{#each budget.steps as s (s.step)}
						<li>
							{s.step === 'jev' ? 'Jev' : 'Cloud model'}: {s.model}
							<span class="muted">{s.priced ? 'has a price' : 'has no price'}</span>
						</li>
					{/each}
				</ul>
			{/if}

			<h3>Limits</h3>
			<form onsubmit={save}>
				<label>
					Monthly budget for the family (US dollars)
					<input bind:value={family} inputmode="decimal" />
				</label>
				<label>
					Of which for research (US dollars)
					<input bind:value={research} inputmode="decimal" />
				</label>
				<label>
					Research requests per plugin per day
					<input bind:value={daily} inputmode="numeric" />
				</label>
				<fieldset>
					<legend>Limits for single plugins (optional)</legend>
					{#each rows as row, i (i)}
						<div class="row">
							<label>
								Plugin
								<input bind:value={row.plugin} aria-label={`Plugin ${i + 1}`} />
							</label>
							<label>
								Dollars a month
								<input bind:value={row.usd} inputmode="decimal" aria-label={`Limit ${i + 1}`} />
							</label>
							<button type="button" onclick={() => removeRow(i)}>Remove limit {i + 1}</button>
						</div>
					{/each}
					<button type="button" onclick={addRow}>Add a plugin limit</button>
				</fieldset>
				<p class="muted">
					Standard values: {money(budget.defaults.family_usd)} a month, {money(
						budget.defaults.research_usd
					)} for research, {budget.defaults.research_daily_limit} research requests a day.
				</p>
				<button type="submit" disabled={busy}>Save limits</button>
			</form>
			{#if message}<p role="status">{message}</p>{/if}
		{/if}
	</section>
{/if}

<style>
	.source {
		display: inline-flex;
		align-items: center;
		min-height: var(--fa-touch);
		overflow-wrap: anywhere;
	}

	progress {
		width: 100%;
	}
	.row {
		display: flex;
		flex-wrap: wrap;
		gap: var(--fa-space);
		align-items: end;
	}
</style>
