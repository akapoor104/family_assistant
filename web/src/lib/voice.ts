// Voice for the intake box (WP-4.6). The browser only records; the home
// server transcribes (CLAUDE.md rule 6). The browser's own recognition
// service is never used (a test scans the source for it).
import { ApiError, getJson, postBlob } from './api.ts';

/** Longest recording, in seconds. */
export const MAX_SECONDS = 60;

/** Types tried in order; the server accepts all of them. */
export const MIME_TYPES = ['audio/webm;codecs=opus', 'audio/ogg', 'audio/mp4'];

/** The first recording type this browser can make, or null. */
export function pickMimeType(): string | null {
	if (typeof MediaRecorder === 'undefined') return null;
	return MIME_TYPES.find((t) => MediaRecorder.isTypeSupported(t)) ?? null;
}

/** Whether this browser can record at all. */
export function canRecord(): boolean {
	return (
		typeof MediaRecorder !== 'undefined' &&
		typeof navigator !== 'undefined' &&
		!!navigator.mediaDevices &&
		typeof navigator.mediaDevices.getUserMedia === 'function' &&
		pickMimeType() !== null
	);
}

/** Whether the server has a working speech server (`GET /api/intake/voice`). */
export async function voiceAvailable(): Promise<boolean> {
	try {
		return (await getJson<{ available: boolean }>('/api/intake/voice')).available === true;
	} catch {
		return false;
	}
}

/** Sends a recording; answers the transcript. */
export const transcribe = (audio: Blob) => postBlob<{ text: string }>('/api/intake/audio', audio);

/** Words for a failed recording or upload. */
export function voiceProblem(e: unknown, failed: string): string {
	if (e instanceof ApiError) {
		if (e.code === 'rate_limited') return 'That is a lot of recordings. Please wait a minute.';
		if (e.code === 'too_large') return 'That recording was too long. Please try a shorter one.';
	}
	return failed;
}
