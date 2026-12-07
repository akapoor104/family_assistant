<!--
	Line, bar or donut chart as plain SVG. The figures are also given as a
	table for screen readers, and a donut lists its slices as text, so
	nothing depends on colour alone.
-->
<script lang="ts">
	import { formatNumber } from '../context.ts';
	import type { Component } from '../types.ts';

	interface Point {
		x: string;
		y: number;
	}
	interface Series {
		label: string;
		points: Point[];
	}

	let { component: c }: { component: Component } = $props();
	const series = $derived((c.series as Series[] | undefined) ?? []);
	const kind = $derived(c.kind === 'bar' || c.kind === 'donut' ? c.kind : 'line');
	const COLOURS = ['var(--fa-accent)', 'var(--fa-ok)', 'var(--fa-attention)', 'var(--fa-urgent)', 'var(--fa-muted)', 'var(--fa-text)'];
	const colour = (i: number) => COLOURS[i % COLOURS.length];

	const W = 320;
	const H = 160;
	const PAD = 8;
	const xs = $derived([...new Set(series.flatMap((s) => s.points.map((p) => p.x)))]);
	const maxY = $derived(Math.max(0, ...series.flatMap((s) => s.points.map((p) => p.y))) || 1);
	const minY = $derived(Math.min(0, ...series.flatMap((s) => s.points.map((p) => p.y))));
	const sy = (y: number) => H - PAD - ((y - minY) / (maxY - minY || 1)) * (H - 2 * PAD);
	const sx = (i: number) => PAD + (xs.length <= 1 ? (W - 2 * PAD) / 2 : (i / (xs.length - 1)) * (W - 2 * PAD));

	function linePoints(s: Series): string {
		return s.points.map((p) => `${sx(xs.indexOf(p.x))},${sy(p.y)}`).join(' ');
	}

	const bars = $derived.by(() => {
		const group = (W - 2 * PAD) / Math.max(xs.length, 1);
		const width = (group * 0.8) / Math.max(series.length, 1);
		return series.flatMap((s, si) =>
			s.points.map((p) => {
				const xi = xs.indexOf(p.x);
				const top = sy(Math.max(p.y, 0));
				const bottom = sy(Math.min(p.y, 0));
				return { x: PAD + xi * group + group * 0.1 + si * width, y: top, w: width, h: Math.max(bottom - top, 1), fill: colour(si) };
			})
		);
	});

	const slices = $derived.by(() => {
		const points = series[0]?.points.filter((p) => p.y > 0) ?? [];
		const total = points.reduce((a, p) => a + p.y, 0) || 1;
		let angle = -Math.PI / 2;
		const r = 60;
		const cx = W / 2;
		const cy = H / 2;
		return points.map((p, i) => {
			const sweep = (p.y / total) * Math.PI * 2;
			const a0 = angle;
			const a1 = angle + Math.min(sweep, Math.PI * 2 - 0.0001);
			angle += sweep;
			const large = sweep > Math.PI ? 1 : 0;
			const d = `M ${cx + r * Math.cos(a0)} ${cy + r * Math.sin(a0)} A ${r} ${r} 0 ${large} 1 ${cx + r * Math.cos(a1)} ${cy + r * Math.sin(a1)}`;
			return { d, stroke: colour(i), label: p.x, value: p.y, share: Math.round((p.y / total) * 100) };
		});
	});

	const summary = $derived(`${c.title ?? 'Chart'}: ${kind} chart of ${series.map((s) => s.label).join(', ')}`);
</script>

<figure class="chart" data-component="chart">
	{#if c.title}<figcaption>{c.title}{#if c.unit}<span class="fa-muted"> ({c.unit})</span>{/if}</figcaption>{/if}
	<svg viewBox="0 0 {W} {H}" role="img" aria-label={summary}>
		{#if kind === 'line'}
			<line x1={PAD} x2={W - PAD} y1={sy(0)} y2={sy(0)} stroke="var(--fa-border)" />
			{#each series as s, i (i)}
				<polyline points={linePoints(s)} fill="none" stroke={colour(i)} stroke-width="3" stroke-linejoin="round" />
				{#each s.points as p (p.x)}
					<circle cx={sx(xs.indexOf(p.x))} cy={sy(p.y)} r="3.5" fill={colour(i)} />
				{/each}
			{/each}
		{:else if kind === 'bar'}
			<line x1={PAD} x2={W - PAD} y1={sy(0)} y2={sy(0)} stroke="var(--fa-border)" />
			{#each bars as b, i (i)}
				<rect x={b.x} y={b.y} width={b.w} height={b.h} fill={b.fill} rx="2" />
			{/each}
		{:else}
			{#each slices as s, i (i)}
				<path d={s.d} fill="none" stroke={s.stroke} stroke-width="22" />
			{/each}
		{/if}
	</svg>
	{#if kind === 'donut'}
		<ul class="legend">
			{#each slices as s, i (i)}
				<li><span class="swatch" style="background: {s.stroke}" aria-hidden="true"></span>{s.label}: {formatNumber(s.value)} ({s.share}%)</li>
			{/each}
		</ul>
	{:else if series.length > 1 || kind === 'line'}
		<ul class="legend" aria-hidden="true">
			{#each series as s, i (i)}
				<li><span class="swatch" style="background: {colour(i)}"></span>{s.label}</li>
			{/each}
		</ul>
	{/if}
	{#if kind !== 'donut'}
		<table class="fa-visually-hidden">
			<caption>{summary}</caption>
			<thead>
				<tr><th scope="col">Point</th>{#each series as s, i (i)}<th scope="col">{s.label}</th>{/each}</tr>
			</thead>
			<tbody>
				{#each xs as x (x)}
					<tr>
						<th scope="row">{x}</th>
						{#each series as s, i (i)}<td>{formatNumber(s.points.find((p) => p.x === x)?.y ?? '')}</td>{/each}
					</tr>
				{/each}
			</tbody>
		</table>
	{/if}
	{#if kind !== 'donut' && xs.length > 0}
		<div class="axis fa-muted" aria-hidden="true"><span>{xs[0]}</span><span>{xs[xs.length - 1]}</span></div>
	{/if}
</figure>

<style>
	figure {
		margin: 0;
	}
	figcaption {
		font-weight: 600;
		margin-bottom: calc(var(--fa-space) * 0.5);
	}
	svg {
		width: 100%;
		max-width: 32rem;
		height: auto;
		display: block;
	}
	.legend {
		display: flex;
		flex-wrap: wrap;
		gap: calc(var(--fa-space) * 1.5);
		list-style: none;
		margin: calc(var(--fa-space) * 0.5) 0 0;
		padding: 0;
	}
	.swatch {
		display: inline-block;
		width: 0.8em;
		height: 0.8em;
		border-radius: 2px;
		margin-right: 0.3em;
	}
	.axis {
		display: flex;
		justify-content: space-between;
		max-width: 32rem;
		font-size: 0.875em;
	}
</style>
