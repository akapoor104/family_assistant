import type { Component as SvelteComponent } from 'svelte';
import Button from './components/Button.svelte';
import Callout from './components/Callout.svelte';
import Card from './components/Card.svelte';
import Chart from './components/Chart.svelte';
import Checklist from './components/Checklist.svelte';
import Confirm from './components/Confirm.svelte';
import Empty from './components/Empty.svelte';
import File from './components/File.svelte';
import Form from './components/Form.svelte';
import Interview from './components/Interview.svelte';
import List from './components/List.svelte';
import Page from './components/Page.svelte';
import Pending from './components/Pending.svelte';
import Progress from './components/Progress.svelte';
import Section from './components/Section.svelte';
import Sources from './components/Sources.svelte';
import Stat from './components/Stat.svelte';
import Table from './components/Table.svelte';
import Timeline from './components/Timeline.svelte';
import type { Component } from './types.ts';

type Renderer = SvelteComponent<{ component: Component }>;

/** Every component type in the view schema (contract 0.1). */
export const COMPONENT_TYPES = [
	'page',
	'section',
	'card',
	'stat',
	'list',
	'table',
	'checklist',
	'timeline',
	'progress',
	'chart',
	'form',
	'button',
	'callout',
	'interview',
	'confirm',
	'empty',
	'file',
	'pending',
	'sources'
] as const;

/**
 * The renderer for a component type; `undefined` for unknown types, which
 * are skipped. A function rather than a table so the recursive imports
 * (containers render `Node`) are only read at render time.
 */
export function componentFor(type: unknown): Renderer | undefined {
	switch (type) {
		case 'page':
			return Page as Renderer;
		case 'section':
			return Section as Renderer;
		case 'card':
			return Card as Renderer;
		case 'stat':
			return Stat as Renderer;
		case 'list':
			return List as Renderer;
		case 'table':
			return Table as Renderer;
		case 'checklist':
			return Checklist as Renderer;
		case 'timeline':
			return Timeline as Renderer;
		case 'progress':
			return Progress as Renderer;
		case 'chart':
			return Chart as Renderer;
		case 'form':
			return Form as Renderer;
		case 'button':
			return Button as Renderer;
		case 'callout':
			return Callout as Renderer;
		case 'interview':
			return Interview as Renderer;
		case 'confirm':
			return Confirm as Renderer;
		case 'empty':
			return Empty as Renderer;
		case 'file':
			return File as Renderer;
		case 'pending':
			return Pending as Renderer;
		case 'sources':
			return Sources as Renderer;
		default:
			return undefined;
	}
}
