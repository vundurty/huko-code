<script lang="ts">
	import '../app.css';
	import { goto } from '$app/navigation';
	import { page } from '$app/state';
	import { Toaster } from '#lib/components/ui/sonner/index.ts';
	import { refresh, session } from '#lib/session.svelte.ts';
	import type { LayoutProps } from './$types';

	let { children }: LayoutProps = $props();
	let failed = $state('');

	refresh().catch((e) => (failed = String(e?.message ?? e)));

	// Send people where they belong: setup first, then login, then the console.
	const path = $derived(page.url.pathname);
	const open = $derived(path === '/login' || path.startsWith('/join/'));
	$effect(() => {
		if (!session.loaded) return;
		if (session.setup && path !== '/setup') goto('/setup', { replaceState: true });
		else if (!session.setup && path === '/setup') goto('/', { replaceState: true });
		else if (!session.setup && !session.me && !open) goto('/login', { replaceState: true });
		else if (session.me && path === '/login') goto('/', { replaceState: true });
	});
</script>

<Toaster position="bottom-right" />
{#if failed}
	<p class="p-8 text-sm text-destructive">Couldn't reach the server: {failed}</p>
{:else if session.loaded}
	{@render children()}
{/if}
