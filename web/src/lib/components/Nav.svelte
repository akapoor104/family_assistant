<script lang="ts">
	interface Props {
		/** Current path, used to mark the active link. */
		path: string;
	}

	let { path }: Props = $props();

	const links = [
		{ href: '/', label: 'Home' },
		{ href: '/tasks', label: 'Tasks' },
		{ href: '/inbox', label: 'Inbox' },
		{ href: '/family', label: 'Family' },
		{ href: '/reviews', label: 'Reviews' },
		{ href: '/feed', label: 'Feed' },
		{ href: '/settings', label: 'Settings' }
	];

	function isCurrent(href: string): boolean {
		return href === '/' ? path === '/' : path === href || path.startsWith(`${href}/`);
	}
</script>

<nav aria-label="Main">
	<ul>
		{#each links as link (link.href)}
			<li>
				<a href={link.href} aria-current={isCurrent(link.href) ? 'page' : undefined}>
					{link.label}
				</a>
			</li>
		{/each}
	</ul>
</nav>

<style>
	ul {
		display: flex;
		flex-wrap: wrap;
		gap: var(--fa-space);
		list-style: none;
		margin: 0;
		padding: 0;
	}

	a {
		display: inline-flex;
		align-items: center;
		min-height: var(--fa-touch);
		min-width: var(--fa-touch);
		padding: 0 calc(var(--fa-space) * 1.5);
		border-radius: var(--fa-radius);
		color: var(--fa-text);
		text-decoration: none;
	}

	a[aria-current='page'] {
		background: var(--fa-accent);
		color: var(--fa-on-accent);
	}

	/* Forced colours (Windows high contrast) drop backgrounds: mark the
	   current page with a border the system colours keep. */
	@media (forced-colors: active) {
		a[aria-current='page'] {
			outline: 2px solid CanvasText;
			outline-offset: -2px;
		}
	}
</style>
