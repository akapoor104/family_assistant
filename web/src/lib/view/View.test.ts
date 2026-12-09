import { fireEvent, render, screen, within } from '@testing-library/svelte';
import { describe, expect, it, vi } from 'vitest';
import { MODES, TOKENS, type Mode } from '#lib/modes.ts';
import schemaEvery from '../../../../schemas/examples/view/valid-every-component.json';
import schemaVehicles from '../../../../schemas/examples/view/valid-vehicles.json';
import View from './View.svelte';
import { COMPONENT_TYPES } from './registry.ts';
import everyComponent from './samples/every-component.json';
import vehicles from './samples/vehicles.json';
import type { Component, ViewHandlers } from './types.ts';

function handlers(overrides: Partial<ViewHandlers> = {}): ViewHandlers {
	return {
		action: vi.fn(async () => {}),
		navigate: vi.fn(),
		...overrides
	};
}

function show(view: unknown, mode: Mode = 'standard', h: ViewHandlers = handlers()) {
	const result = render(View, { view: view as Component, mode, handlers: h });
	return { ...result, h };
}

const page = (...children: unknown[]) => ({ type: 'page', title: 'Test', children });

/** Types drawn only where input is accepted. */
const INTERACTIVE = new Set(['form', 'interview', 'button']);

describe('samples', () => {
	it('are the contract examples', () => {
		expect(everyComponent).toEqual(schemaEvery);
		expect(vehicles).toEqual(schemaVehicles);
	});

	it('cover every component type', () => {
		const seen = new Set<string>();
		const walk = (v: unknown) => {
			if (Array.isArray(v)) v.forEach(walk);
			else if (v && typeof v === 'object') {
				const o = v as Record<string, unknown>;
				if (typeof o.type === 'string') seen.add(o.type);
				// A file component's `file` is a file reference, whose `type` is a media type.
				for (const [key, value] of Object.entries(o)) if (key !== 'file') walk(value);
			}
		};
		walk(everyComponent);
		expect([...seen].sort()).toEqual([...COMPONENT_TYPES].sort());
	});
});

describe('every component in every mode', () => {
	for (const mode of MODES) {
		it(`renders in ${mode} mode`, () => {
			const { container } = show(everyComponent, mode);
			const root = container.querySelector('.fa-view');
			expect(root).toHaveAttribute('data-mode', mode);
			for (const type of COMPONENT_TYPES) {
				const drawn = container.querySelectorAll(`[data-component="${type}"]`).length;
				if (TOKENS[mode].readOnly && INTERACTIVE.has(type)) {
					expect(drawn, `${type} in ${mode}`).toBe(0);
				} else {
					expect(drawn, `${type} in ${mode}`).toBeGreaterThan(0);
				}
			}
		});
	}

	it('honours hide_in', () => {
		const { container } = show(everyComponent, 'kid');
		// The donut is hidden in Kid mode; the line chart is not.
		expect(container.querySelectorAll('[data-component="chart"]')).toHaveLength(1);
		const std = show(everyComponent, 'standard').container;
		expect(std.querySelectorAll('[data-component="chart"]')).toHaveLength(2);
	});

	it('offers no input in Hub mode', () => {
		const { container } = show(everyComponent, 'hub');
		expect(container.querySelectorAll('input, select, textarea, form')).toHaveLength(0);
		expect(container.querySelectorAll('button')).toHaveLength(0);
		// Checklist ticks are still shown.
		expect(screen.getByText('(done)')).toBeInTheDocument();
	});
});

describe('mode tokens', () => {
	it('uses simple wording where the mode asks for it', () => {
		show(everyComponent, 'kid');
		expect(screen.getByText("Check the car's book too.")).toBeInTheDocument();
		expect(screen.queryByText(/Intervals are typical figures/)).not.toBeInTheDocument();
	});

	it('uses full wording in Standard mode', () => {
		show(everyComponent, 'standard');
		expect(screen.getByText(/Intervals are typical figures/)).toBeInTheDocument();
	});

	it('hides money fields in Kid mode', () => {
		const view = page({
			type: 'form',
			action: 'save',
			fields: [
				{ name: 'what', label: 'What', kind: 'text' },
				{ name: 'cost', label: 'Cost', kind: 'money' }
			]
		});
		show(view, 'kid');
		expect(screen.queryByLabelText('Cost')).not.toBeInTheDocument();
		expect(screen.getByLabelText('What')).toBeInTheDocument();
	});

	it('limits long lists to the items per screen, with a way to see the rest', async () => {
		const items = Array.from({ length: 10 }, (_, i) => ({ id: `i${i}`, title: `Item ${i}` }));
		show(page({ type: 'list', items }), 'senior');
		expect(screen.getAllByRole('listitem')).toHaveLength(TOKENS.senior.itemsPerScreen);
		await fireEvent.click(screen.getByRole('button', { name: 'Show 7 more' }));
		expect(screen.getAllByRole('listitem')).toHaveLength(10);
	});

	it('says how many more in Hub mode instead of a button', () => {
		const items = Array.from({ length: 10 }, (_, i) => ({ id: `i${i}`, title: `Item ${i}` }));
		show(page({ type: 'list', items }), 'hub');
		expect(screen.getByText(`and ${10 - TOKENS.hub.itemsPerScreen} more`)).toBeInTheDocument();
	});
});

describe('actions', () => {
	it('asks before a button with confirm runs its action', async () => {
		const { h } = show(everyComponent);
		await fireEvent.click(screen.getByRole('button', { name: 'Delete vehicle' }));
		expect(h.action).not.toHaveBeenCalled();
		expect(screen.getByText('Delete the family car and its history?')).toBeInTheDocument();
		await fireEvent.click(screen.getByRole('button', { name: 'Yes' }));
		expect(h.action).toHaveBeenCalledWith('delete_vehicle', { id: 'v1' });
	});

	it('submits form values over the form payload', async () => {
		const { h } = show(everyComponent);
		const form = screen.getByRole('heading', { name: 'Add a vehicle' }).closest('form')!;
		await fireEvent.input(within(form).getByLabelText(/Name/), { target: { value: '  Blue van ' } });
		await fireEvent.input(within(form).getByLabelText('Odometer'), { target: { value: '1200' } });
		await fireEvent.change(within(form).getByLabelText('Fuel'), { target: { value: 'electric' } });
		await fireEvent.click(within(form).getByRole('button', { name: 'Save' }));
		expect(h.action).toHaveBeenCalledWith('add_vehicle', {
			kind: 'car',
			label: 'Blue van',
			odometer: 1200,
			fuel: 'electric',
			shared: true,
			condition: 3
		});
	});

	it('does not submit with a required field empty', async () => {
		const { h } = show(everyComponent);
		const form = screen.getByRole('heading', { name: 'Add a vehicle' }).closest('form')!;
		await fireEvent.click(within(form).getByRole('button', { name: 'Save' }));
		expect(h.action).not.toHaveBeenCalled();
		expect(within(form).getByRole('alert')).toHaveTextContent('Please fill in: Name.');
	});

	it('shows the error when an action fails', async () => {
		const h = handlers({ action: vi.fn(async () => Promise.reject(new Error('Odometer went backwards.'))) });
		show(vehicles, 'standard', h);
		await fireEvent.click(screen.getByRole('button', { name: 'Mark done' }));
		expect(await screen.findByRole('alert')).toHaveTextContent('Odometer went backwards.');
	});

	it('runs the checklist action and undoes the tick when it fails', async () => {
		let fail = false;
		const action = vi.fn(async () => {
			if (fail) throw new Error('No.');
		});
		show(everyComponent, 'standard', handlers({ action }));
		const gutters = screen.getByRole('checkbox', { name: 'Clean gutters' });
		await fireEvent.click(gutters);
		expect(action).toHaveBeenCalledWith('tick', { list: 'spring', item: 'gutters', checked: true });
		expect(gutters).toBeChecked();
		fail = true;
		await fireEvent.click(gutters);
		await screen.findByRole('alert');
		expect(gutters).toBeChecked();
	});

	it('opens views from list items, buttons and the confirm card', async () => {
		const { h } = show(everyComponent);
		await fireEvent.click(screen.getByRole('button', { name: 'Family car' }));
		expect(h.navigate).toHaveBeenCalledWith('vehicle', { id: 'v1' });
		await fireEvent.click(screen.getByRole('button', { name: 'Add a vehicle' }));
		expect(h.navigate).toHaveBeenCalledWith('add_vehicle', {});
		await fireEvent.click(screen.getByRole('button', { name: 'Edit' }));
		expect(h.navigate).toHaveBeenCalledWith('add_service', { service: 'tire_rotation' });
	});

	it('walks an interview, saving each step', async () => {
		const { h } = show(everyComponent);
		const interview = screen.getByText('Health check-in').closest('form')!;
		expect(within(interview).getByText('Step 1 of 2: Sleep')).toBeInTheDocument();
		await fireEvent.click(within(interview).getByRole('button', { name: 'Next' }));
		expect(h.action).toHaveBeenCalledWith('save_checkin', { step: 'sleep', values: { sleep_hours: 7 } });
		expect(await within(interview).findByText('Step 2 of 2: Mood')).toBeInTheDocument();
		await fireEvent.input(within(interview).getByLabelText('Mood'), { target: { value: '4' } });
		await fireEvent.click(within(interview).getByRole('button', { name: 'Finish' }));
		expect(h.action).toHaveBeenLastCalledWith('finish_checkin', { sleep_hours: 7, mood: 4 });
	});

	it('resumes an interview at start_step with the saved values', async () => {
		const interview = {
			type: 'interview',
			action: 'finish',
			save_action: 'save',
			start_step: 'second',
			values: { first_answer: 'kept', second_answer: 12 },
			steps: [
				{ id: 'first', title: 'First', fields: [{ name: 'first_answer', label: 'First answer', kind: 'text' }] },
				{ id: 'second', title: 'Second', fields: [{ name: 'second_answer', label: 'Second answer', kind: 'number' }] }
			]
		};
		const { h } = show(page(interview));
		expect(screen.getByText('Step 2 of 2: Second')).toBeInTheDocument();
		expect(screen.getByLabelText('Second answer')).toHaveValue(12);
		// Earlier answers are sent too, and Back shows them.
		await fireEvent.click(screen.getByRole('button', { name: 'Finish' }));
		expect(h.action).toHaveBeenCalledWith('finish', { first_answer: 'kept', second_answer: 12 });
		await fireEvent.click(screen.getByRole('button', { name: 'Back' }));
		expect(screen.getByLabelText('First answer')).toHaveValue('kept');
	});
});

describe('safety', () => {
	it('shows only https source links, opening in a new tab', () => {
		show(
			page({
				type: 'sources',
				items: [
					{ title: 'Good', url: 'https://example.org/a' },
					{ title: 'Bad', url: 'javascript:alert(1)' },
					{ title: 'Plain', url: 'http://example.org/b' }
				]
			})
		);
		const good = screen.getByRole('link', { name: /^Good/ });
		expect(good).toHaveAttribute('href', 'https://example.org/a');
		expect(good).toHaveAttribute('rel', expect.stringContaining('noopener'));
		expect(screen.queryByText('Bad')).not.toBeInTheDocument();
		expect(screen.queryByText('Plain')).not.toBeInTheDocument();
	});

	it('treats plugin text as text, and skips unknown components', () => {
		const { container } = show(
			page(
				{ type: 'callout', kind: 'info', text: '<img src=x onerror=alert(1)>' },
				{ type: 'html', html: '<b>no</b>' }
			)
		);
		expect(screen.getByText('<img src=x onerror=alert(1)>')).toBeInTheDocument();
		expect(container.querySelector('img')).toBeNull();
		expect(container.querySelector('b')).toBeNull();
	});

	it('opens attachments through the server', () => {
		show(everyComponent);
		expect(screen.getByRole('link', { name: /^warranty.pdf/ })).toHaveAttribute('href', '/api/files/fil_01JEXAMPLE');
	});
});
