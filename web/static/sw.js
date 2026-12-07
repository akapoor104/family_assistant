// Service worker: shows web push messages and opens the app when one is
// tapped. It caches nothing (no fetch handler, no Cache Storage), so a shared
// device keeps no notification content. The server only ever sends what may
// leave it: for a sensitive item that is a generic title (CLAUDE.md rule 6).

self.addEventListener('install', () => self.skipWaiting());
self.addEventListener('activate', (event) => event.waitUntil(self.clients.claim()));

self.addEventListener('push', (event) => {
	let data = {};
	try {
		data = event.data ? event.data.json() : {};
	} catch {
		data = {};
	}
	const title = typeof data.title === 'string' && data.title ? data.title : 'Family Assistant';
	const options = {
		body: typeof data.body === 'string' ? data.body : '',
		// One notification per inbox item.
		tag: typeof data.id === 'string' ? data.id : undefined,
		icon: '/icon.svg',
		data: { url: typeof data.url === 'string' ? data.url : '/inbox' },
		requireInteraction: data.severity === 'urgent'
	};
	event.waitUntil(self.registration.showNotification(title, options));
});

self.addEventListener('notificationclick', (event) => {
	event.notification.close();
	const target = new URL(event.notification.data?.url ?? '/inbox', self.location.origin);
	// Only ever open this app, whatever the message said.
	const url = target.origin === self.location.origin ? target.href : self.location.origin + '/inbox';
	event.waitUntil(
		self.clients.matchAll({ type: 'window', includeUncontrolled: true }).then((windows) => {
			for (const w of windows) {
				if (w.url.startsWith(self.location.origin) && 'focus' in w) {
					return w.navigate(url).then((c) => (c ?? w).focus());
				}
			}
			return self.clients.openWindow(url);
		})
	);
});
