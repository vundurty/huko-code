<script lang="ts">
	import Wordmark from '#lib/components/Wordmark.svelte';
	import type { LayoutProps } from './$types';

	let { children }: LayoutProps = $props();
</script>

<main class="flex min-h-svh flex-col items-center justify-center gap-8 p-6">
	<div class="font-heading flex items-baseline gap-2 text-3xl">
		<span class="text-muted-foreground">huko</span>
		<Wordmark />
	</div>
	<div class="w-full max-w-sm">
		{@render children()}
	</div>
	<p class="text-muted-foreground text-xs">Runs on your own server. huko never sees your code or keys.</p>
</main>
