<script lang="ts">
	// The top of every console page: the sidebar toggle, a title, a line under
	// it, and the page's main actions on the right. On phones it stays at the
	// top, the line under the title goes and the way back is an arrow.
	import type { Snippet } from 'svelte';
	import ChevronLeft from '@lucide/svelte/icons/chevron-left';
	import { Trigger } from '#lib/components/ui/sidebar/index.ts';

	let {
		title,
		description,
		back,
		actions,
	}: { title: string; description?: string; back?: { href: string; label: string }; actions?: Snippet } = $props();
</script>

<header class="bg-background flex items-center gap-3 border-b px-4 py-3 max-md:sticky max-md:top-0 max-md:z-30 max-md:h-14 max-md:gap-2 max-md:py-0 md:px-6">
	<Trigger class="-ms-1 max-md:hidden" />
	{#if back}
		<a href={back.href} class="text-muted-foreground hover:text-foreground -ms-2 grid size-9 shrink-0 place-items-center md:hidden" aria-label="Back to {back.label}"><ChevronLeft class="size-5" /></a>
	{/if}
	<div class="min-w-0 flex-1">
		{#if back}
			<a href={back.href} class="text-muted-foreground hover:text-foreground text-xs max-md:hidden">← {back.label}</a>
		{/if}
		<h1 class="truncate text-xl leading-tight">{title}</h1>
		{#if description}<p class="text-muted-foreground truncate text-sm max-md:hidden">{description}</p>{/if}
	</div>
	{#if actions}<div class="flex shrink-0 items-center gap-2">{@render actions()}</div>{/if}
</header>
