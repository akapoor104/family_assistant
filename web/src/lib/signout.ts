import { postJson, resetApi } from '#lib/api.ts';

/**
 * Signs out. The browser's web push registration goes first, on the server and
 * in the browser, so nothing is pushed here once the next person picks the
 * device up. Push cleanup is best effort: it never blocks signing out.
 */
export async function signOut(): Promise<void> {
	try {
		const reg = await navigator.serviceWorker?.getRegistration('/sw.js');
		const sub = await reg?.pushManager?.getSubscription();
		if (sub) {
			await postJson('/api/notifications/push/unsubscribe', { endpoint: sub.endpoint }).catch(
				() => {}
			);
			await sub.unsubscribe().catch(() => {});
		}
	} catch {
		// No service worker or push support here.
	}
	await postJson('/auth/logout');
	resetApi();
}
