<script lang="ts">
	// Hidden / Read / Edit for one folder. A dimmed choice means the level is
	// inherited; a solid one means this folder has its own rule.
	import type { Level } from '#lib/api.ts';
	import { LEVELS } from '#lib/api.ts';
	import { cn } from '#lib/utils.ts';

	let {
		level,
		own,
		label,
		disabled = false,
		onpick,
	}: { level: Level; own: boolean; label: string; disabled?: boolean; onpick: (l: Level) => void } = $props();

	const tone: Record<Level, string> = {
		Hidden: 'bg-destructive/15 text-destructive',
		Read: 'bg-sky-500/15 text-sky-700 dark:text-sky-300',
		Edit: 'bg-primary/25 text-lime-800 dark:bg-primary/20 dark:text-primary',
	};
</script>

<div role="group" aria-label={label} class="inline-flex shrink-0 rounded-md border p-0.5">
	{#each LEVELS as l (l)}
		<button
			type="button"
			aria-pressed={level === l}
			{disabled}
			onclick={() => onpick(l)}
			class={cn(
				'h-8 w-12 rounded-[5px] text-[11px] font-medium sm:w-16 sm:text-xs transition-colors disabled:cursor-not-allowed',
				level === l ? tone[l] : 'text-muted-foreground hover:bg-muted',
				level === l && !own && 'opacity-60',
			)}
		>
			{l}
		</button>
	{/each}
</div>
