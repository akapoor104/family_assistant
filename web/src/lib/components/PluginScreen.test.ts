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

	it('asks for another member\'s data with the subject', async () => {
		const calls = fakeFetch({ 'GET /api/plugins/template/view/home': page(0) });
		render(PluginScreen, { plugin: 'template', view: 'home', subject: 'm_ben' });
		await screen.findByRole('heading', { name: 'Notes' });
		expect(calls[0].path).toBe('/api/plugins/template/view/home?subject=m_ben');
	});

	it('shows the summary card when the viewer may see the summary only', async () => {
		fakeFetch({
			'GET /api/plugins/template/view/home': {
				status: 200,
				body: {
					plugin: 'template',
					version: '0.1.0',
					subject: 'm_ana',
					level: 'summary',
					summary: { status: 'ok', headline: 'On track' }
				}
			}
		});
		render(PluginScreen, { plugin: 'template', view: 'home' });
		expect(await screen.findByText('On track')).toBeInTheDocument();
		expect(screen.queryByRole('heading', { name: 'Notes' })).toBeNull();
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

	it('uploads an attachment for the plugin and sends its reference with the form', async () => {
		const ref = { id: 'fil_ABC', name: 'w.txt', type: 'text/plain', size: 3 };
		const calls = fakeFetch({
			'GET /api/me': ME,
			'GET /api/plugins/template/view/home': {
				body: {
					plugin: 'template',
					version: '0.1.0',
					subject: 'm_ana',
					level: 'full',
					screen: {
						type: 'page',
						title: 'Notes',
						children: [
							{
								type: 'form',
								action: 'add_note',
								submit_label: 'Add',
								fields: [
									{ name: 'text', label: 'New note', kind: 'text' },
									{ name: 'attachment', label: 'Attach', kind: 'upload' }
								]
							}
						]
					}
				}
			},
			'POST /api/files': { status: 201, body: { ...ref, data_class: 'personal', uploaded_by: 'm_ana', at: '2027-01-01T00:00:00Z' } },
			'POST /api/plugins/template/action/add_note': { body: { result: { ok: true, message: 'Note added' } } }
		});
		render(PluginScreen, { plugin: 'template', view: 'home' });
		const input = (await screen.findByLabelText('Attach')) as HTMLInputElement;
		const file = new File(['abc'], 'w.txt', { type: 'text/plain' });
		await fireEvent.change(input, { target: { files: [file] } });
		await vi.waitFor(() => expect(calls.some((c) => c.path === '/api/files')).toBe(true));
		const up = calls.find((c) => c.path === '/api/files')!;
		expect(up.headers['x-csrf-token']).toBe('tok');
		expect((up.body as Record<string, unknown>).plugin).toBe('template');

		await fireEvent.input(screen.getByLabelText('New note'), { target: { value: 'Fridge' } });
		await vi.waitFor(() => expect(screen.getByText(/w\.txt/)).toBeInTheDocument());
		await fireEvent.click(screen.getByRole('button', { name: 'Add' }));
		await vi.waitFor(() => expect(calls.some((c) => c.path.endsWith('/action/add_note'))).toBe(true));
		const post = calls.find((c) => c.path.endsWith('/action/add_note'))!;
		expect((post.body as { payload: Record<string, unknown> }).payload).toMatchObject({ text: 'Fridge', attachment: { id: 'fil_ABC' } });
	});

	it('explains a refused upload', async () => {
		fakeFetch({
			'GET /api/me': ME,
			'GET /api/plugins/template/view/home': {
				body: {
					plugin: 'template',
					version: '0.1.0',
					subject: 'm_ana',
					level: 'full',
					screen: {
						type: 'page',
						title: 'Notes',
						children: [{ type: 'form', action: 'add_note', fields: [{ name: 'f', label: 'Attach', kind: 'upload' }] }]
					}
				}
			},
			'POST /api/files': { status: 413, body: { error: 'too_large' } }
		});
		render(PluginScreen, { plugin: 'template', view: 'home' });
		const input = (await screen.findByLabelText('Attach')) as HTMLInputElement;
		await fireEvent.change(input, { target: { files: [new File(['x'], 'big.pdf')] } });
		expect(await screen.findByText('That file is too big. The limit is 20 MB.')).toBeInTheDocument();
	});

	it('says a plugin the system paused is paused, without data or an error', async () => {
		fakeFetch({
			'GET /api/plugins/template/view/home': { status: 423, body: { error: 'plugin_suspended' } }
		});
		render(PluginScreen, { plugin: 'template', view: 'home' });
		expect(await screen.findByRole('heading', { name: 'Paused by the system' })).toBeInTheDocument();
		expect(screen.getByText(/An admin has been told/)).toBeInTheDocument();
		expect(screen.queryByRole('alert')).toBeNull();
	});
});
