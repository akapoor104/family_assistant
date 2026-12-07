/**
 * Screen descriptions from plugins (`schemas/view.schema.json`, contract 0.1).
 *
 * The server validates every screen before sending it, so these types
 * describe valid input; the renderer still treats every string as text and
 * ignores anything it does not know.
 */

export type Status = 'ok' | 'attention' | 'urgent' | 'none';
export type Payload = Record<string, unknown>;

export interface Base {
	type: string;
	id?: string;
	hide_in?: string[];
	simple_text?: string;
}

export interface Button extends Base {
	type: 'button';
	label: string;
	action?: string;
	payload?: Payload;
	view?: string;
	params?: Payload;
	style?: 'primary' | 'secondary' | 'danger';
	confirm?: string;
}

export interface Field {
	name: string;
	label: string;
	kind: 'text' | 'number' | 'money' | 'date' | 'select' | 'toggle' | 'slider' | 'longtext' | 'upload';
	required?: boolean;
	value?: string | number | boolean | null;
	placeholder?: string;
	help?: string;
	options?: { value: string; label: string }[];
	min?: number;
	max?: number;
	step?: number;
	max_length?: number;
	accept?: string[];
	data_class?: 'public' | 'personal' | 'sensitive';
	hide_in?: string[];
	simple_text?: string;
}

export interface ListItem {
	id?: string;
	title: string;
	subtitle?: string;
	note?: string;
	status?: Status;
	view?: string;
	params?: Payload;
	actions?: Button[];
}

export interface FileRef {
	id: string;
	name: string;
	type: string;
	size: number;
	[key: string]: unknown;
}

/** Any component; specific fields are read where the type is known. */
export interface Component extends Base {
	[key: string]: unknown;
}

/** What the page hosting a screen does on the renderer's behalf. */
export interface ViewHandlers {
	/** Runs a plugin action. Rejects with an Error whose message is shown. */
	action(name: string, payload: Payload): Promise<void>;
	/** Opens another view of the same plugin. */
	navigate(view: string, params: Payload): void;
	/** Uploads a file for an `upload` field; absent where uploads are off. */
	upload?(file: File, field: Field): Promise<FileRef>;
	/** Where an attachment opens. Default `/api/files/<id>`. */
	fileUrl?(id: string): string;
}
