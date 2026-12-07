import { fireEvent, render, screen } from '@testing-library/svelte';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { ME, fakeFetch } from '#lib/test-fetch.ts';
import PluginScreen from './PluginScreen.svelte';

afterEach(() => vi.unstubAllGlobals());

function page(count: number) {
	return {
		status: 200,
		body: {
			plugin: 'template',
			version: '0.1.0',
			subject: 'm_ana',
			level: 'full',
			screen: {
				type: 'page',
				title: 'Notes',
				children: [
					{ type: 'stat', label: 'Open notes', value: count },
					{ type: 'button', label: 'Add', action: 'add_note', payload: { text: 'Milk' } },
					{ type: 'button', label: 'Open note', view: 'note', params: { id: 'n1' } }
				]
			}
		}
	};
}

describe('PluginScreen', () => {
	it('renders the screen from the server', async () => {
		const calls = fakeFetch({ 'GET /api/plugins/template/view/home': page(0) });
		render(PluginScreen, { plugin: 'template', view: 'home', params: { tab: 'all' } });
		expect(await screen.findByRole('heading', { name: 'Notes' })).toBeInTheDocument();
		expect(calls[0].path).toBe('/api/plugins/template/view/home?params=%7B%22tab%22%3A%22all%22%7D');
	});

	it('runs an action with the cross-site token and reloads', async () => {
		let count = 0;
		const calls = fakeFetch({
			'GET /api/me': ME,
			'GET /api/plugins/template/view/home': () => page(count),
			'POST /api/plugins/template/action/add_note': () => {
				count = 1;
				return { body: { plugin: 'template', version: '0.1.0', subject: 'm_ana', result: { ok: true, message: 'Note added' } } };
			}
		});
		render(PluginScreen, { plugin: 'template', view: 'home' });
		await fireEvent.click(await screen.findByRole('button', { name: 'Add' }));
		expect(await screen.findByText('Note added')).toBeInTheDocument();
		const post = calls.find((c) => c.method === 'POST')!;
		expect(post.headers['x-csrf-token']).toBe('tok');
		expect(post.body).toEqual({ payload: { text: 'Milk' } });
		expect(await screen.findByText('1')).toBeInTheDocument();
	});

	it('shows a refusal as an error', async () => {
		fakeFetch({
			'GET /api/me': ME,
			'GET /api/plugins/template/view/home': page(0),
			'POST /api/plugins/template/action/add_note': { status: 400, body: { error: 'invalid' } }
		});
		render(PluginScreen, { plugin: 'template', view: 'home' });
		await fireEvent.click(await screen.findByRole('button', { name: 'Add' }));
		expect(await screen.findByText('Please check what you entered.')).toBeInTheDocument();
	});

	it('opens other views through go', async () => {
		fakeFetch({ 'GET /api/plugins/template/view/home': page(0) });
		const go = vi.fn();
		render(PluginScreen, { plugin: 'template', view: 'home', go });
		await fireEvent.click(await screen.findByRole('button', { name: 'Open note' }));
		expect(go).toHaveBeenCalledWith('/p/template/note?params=%7B%22id%22%3A%22n1%22%7D');
	});

	it('says when the plugin is not available', async () => {
		fakeFetch({});
		render(PluginScreen, { plugin: 'nope', view: 'home' });
		expect(await screen.findByRole('alert')).toHaveTextContent('This is not available.');
	});
});
