<script lang="ts">
	import AppSidebar from '#lib/components/AppSidebar.svelte';
	import BottomNav from '#lib/components/BottomNav.svelte';
	import * as Sidebar from '#lib/components/ui/sidebar/index.ts';
	import { session } from '#lib/session.svelte.ts';
	import type { LayoutProps } from './$types';

	let { children }: LayoutProps = $props();
</script>

{#if session.me}
	<Sidebar.Provider>
		<AppSidebar />
		<Sidebar.Inset class="max-md:pb-[calc(3.5rem+env(safe-area-inset-bottom))]">
			{@render children()}
		</Sidebar.Inset>
		<BottomNav />
	</Sidebar.Provider>
{/if}
