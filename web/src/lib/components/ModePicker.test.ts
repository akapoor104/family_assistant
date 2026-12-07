import { fireEvent, render, screen } from '@testing-library/svelte';
import { describe, expect, it, vi } from 'vitest';
import ModePicker from './ModePicker.svelte';

describe('ModePicker', () => {
	it('offers all four modes with the current one checked', () => {
		render(ModePicker, { value: 'senior', onchange: () => {} });
		for (const label of ['Standard', 'Kid', 'Senior', 'Hub']) {
			expect(screen.getByRole('radio', { name: label })).toBeInTheDocument();
		}
		expect(screen.getByRole('radio', { name: 'Senior' })).toBeChecked();
		expect(screen.getByRole('radio', { name: 'Standard' })).not.toBeChecked();
	});

	it('reports the chosen mode', async () => {
		const onchange = vi.fn();
		render(ModePicker, { value: 'standard', onchange });
		await fireEvent.click(screen.getByRole('radio', { name: 'Hub' }));
		expect(onchange).toHaveBeenCalledWith('hub');
	});
});
