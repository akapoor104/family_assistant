import { DEFAULT_MODE, TOKENS, isMode, type Mode } from './modes.ts';

const STORAGE_KEY = 'fa.mode';

/**
 * The mode in use on this device.
 *
 * Placeholder until fa-server exists: the choice is kept in this browser only.
 * Once sessions land, the server supplies the member's mode (and a guardian
 * sets it for Kid-role accounts); this store then only mirrors it.
 */
class ModeState {
	current = $state<Mode>(DEFAULT_MODE);

	get tokens() {
		return TOKENS[this.current];
	}

	load() {
		try {
			const saved = localStorage.getItem(STORAGE_KEY);
			if (isMode(saved)) this.current = saved;
		} catch {
			// Storage unavailable (private browsing, tests): keep the default.
		}
	}

	set(mode: Mode) {
		this.current = mode;
		try {
			localStorage.setItem(STORAGE_KEY, mode);
		} catch {
			// Not persisted; the choice still applies for this visit.
		}
	}
}

export const mode = new ModeState();
