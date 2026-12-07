import type { Payload, ViewHandlers } from './types.ts';

/** Busy and error state for one control that runs plugin actions. */
export class ActionState {
	busy = $state(false);
	error = $state('');

	/** Runs `name`; true when it succeeded. Errors are shown, never thrown. */
	async run(handlers: ViewHandlers, name: string, payload: Payload): Promise<boolean> {
		if (this.busy) return false;
		this.busy = true;
		this.error = '';
		try {
			await handlers.action(name, payload);
			return true;
		} catch (e) {
			this.error = e instanceof Error && e.message ? e.message : 'That did not work. Please try again.';
			return false;
		} finally {
			this.busy = false;
		}
	}
}
