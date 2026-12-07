import type { Field, Payload } from './types.ts';

/** Starting values of fields, by name. */
export function initialValues(fields: Field[], saved: Payload = {}): Payload {
	const values: Payload = {};
	for (const f of fields) {
		if (f.name in saved) values[f.name] = saved[f.name];
		else if (f.value !== undefined && f.value !== null) values[f.name] = f.value;
		else if (f.kind === 'toggle') values[f.name] = false;
	}
	return values;
}

/** Names of required fields that have no value. */
export function missing(fields: Field[], values: Payload): string[] {
	return fields
		.filter((f) => f.required)
		.filter((f) => {
			const v = values[f.name];
			return v === undefined || v === null || (typeof v === 'string' && v.trim() === '');
		})
		.map((f) => f.label);
}

/** The values of the shown fields only, trimmed, with empty text dropped. */
export function collect(fields: Field[], values: Payload): Payload {
	const out: Payload = {};
	for (const f of fields) {
		let v = values[f.name];
		if (typeof v === 'string') v = v.trim();
		if (v === undefined || v === '') continue;
		out[f.name] = v;
	}
	return out;
}
