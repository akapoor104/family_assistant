<script lang="ts">
	import Node from '../Node.svelte';
	import { formatNumber, viewContext, words } from '../context.ts';
	import type { Button, Component } from '../types.ts';
	import More from './More.svelte';

	interface Column {
		key: string;
		label: string;
		align?: 'start' | 'end' | 'center';
	}
	interface Row {
		cells: Record<string, string | number | null>;
		actions?: Button[];
	}

	let { component: c }: { component: Component } = $props();
	const ctx = viewContext();
	const columns = $derived((c.columns as Column[] | undefined) ?? []);
	const rows = $derived((c.rows as Row[] | undefined) ?? []);
	const hasActions = $derived(!ctx.tokens.readOnly && rows.some((r) => r.actions?.length));
	let expanded = $state(false);
	const visible = $derived(expanded ? rows : rows.slice(0, ctx.tokens.itemsPerScreen));
</script>

<div class="table-wrap" data-component="table">
	{#if rows.length === 0}
		<p class="fa-muted">{words(c, String(c.empty_text ?? 'Nothing here yet.'), ctx)}</p>
	{:else}
		<table>
			<thead>
				<tr>
					{#each columns as col (col.key)}
						<th scope="col" class={col.align ?? 'start'}>{col.label}</th>
					{/each}
					{#if hasActions}<th scope="col"><span class="fa-visually-hidden">Actions</span></th>{/if}
				</tr>
			</thead>
			<tbody>
				{#each visible as row, i (i)}
					<tr>
						{#each columns as col (col.key)}
							{@const cell = row.cells[col.key]}
							<td class={col.align ?? 'start'}>{cell === null || cell === undefined ? '—' : formatNumber(cell)}</td>
						{/each}
						{#if hasActions}
							<td>
								{#each row.actions ?? [] as action, j (j)}
									<Node component={action as unknown as Component} />
								{/each}
							</td>
						{/if}
					</tr>
				{/each}
			</tbody>
		</table>
		<More hidden={rows.length - visible.length} onshow={() => (expanded = true)} />
	{/if}
</div>

<style>
	.table-wrap {
		overflow-x: auto;
	}
	table {
		border-collapse: collapse;
		width: 100%;
	}
	th,
	td {
		padding: calc(var(--fa-space) * 0.75) var(--fa-space);
		border-bottom: 1px solid var(--fa-border);
	}
	th {
		font-weight: 600;
	}
	.start {
		text-align: start;
	}
	.end {
		text-align: end;
	}
	.center {
		text-align: center;
	}
</style>
