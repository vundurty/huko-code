<script lang="ts">
	// A review's changes, file by file: line numbers, what was removed and
	// added, and a sticky file name. Big files start folded. Long lines scroll
	// sideways inside their file, so the page itself never does.
	import ChevronRight from '@lucide/svelte/icons/chevron-right';
	import type { DiffFile } from '#lib/diff.ts';
	import { cn } from '#lib/utils.ts';

	let { files, cut = false }: { files: DiffFile[]; cut?: boolean } = $props();

	const BIG = 400;
	let folded = $state<Record<string, boolean>>({});
	const isFolded = (f: DiffFile) => folded[f.path] ?? f.lines.length > BIG;
	const toggle = (f: DiffFile) => (folded[f.path] = !isFolded(f));

	const label = { added: 'New', deleted: 'Deleted', renamed: 'Renamed', changed: '' } as const;
</script>

<div class="flex flex-col gap-4">
	{#each files as f (f.path)}
		<section id="file-{f.path}" class="rounded-lg border max-md:-mx-4 max-md:rounded-none max-md:border-x-0">
			<button
				type="button"
				class="bg-muted/60 hover:bg-muted sticky top-0 z-10 flex w-full items-center gap-2 border-b px-3 py-2 text-start text-sm max-md:top-14"
				aria-expanded={!isFolded(f)}
				onclick={() => toggle(f)}
			>
				<ChevronRight class={cn('text-muted-foreground size-4 shrink-0 transition-transform', !isFolded(f) && 'rotate-90')} />
				<span class="min-w-0 flex-1 truncate font-mono text-[13px]">
					{#if f.from}<span class="text-muted-foreground">{f.from} → </span>{/if}{f.path}
				</span>
				{#if label[f.status]}<span class="text-muted-foreground shrink-0 text-xs">{label[f.status]}</span>{/if}
				{#if !f.binary}
					<span class="shrink-0 font-mono text-xs tabular-nums">
						<span class="text-good">+{f.added}</span>
						<span class="text-destructive ms-1">−{f.removed}</span>
					</span>
				{/if}
			</button>
			{#if !isFolded(f)}
				{#if f.binary}
					<p class="text-muted-foreground px-4 py-3 text-sm">A binary file: no lines to show.</p>
				{:else if f.lines.length === 0}
					<p class="text-muted-foreground px-4 py-3 text-sm">{f.status === 'renamed' ? 'Moved without changes.' : 'No changes to the text.'}</p>
				{:else}
					<div class="overflow-x-auto">
						<table class="w-full border-collapse font-mono text-[12.5px] leading-5">
							<tbody>
								{#each f.lines as l, i (i)}
									{#if l.kind === 'hunk'}
										<tr class="bg-muted/40 text-muted-foreground">
											<td colspan="3" class="px-3 py-0.5 whitespace-pre">{l.text}</td>
										</tr>
									{:else if l.kind === 'note'}
										<tr class="text-muted-foreground">
											<td colspan="2"></td>
											<td class="px-3 italic">{l.text}</td>
										</tr>
									{:else}
										<tr class={cn(l.kind === 'add' && 'bg-good/10', l.kind === 'del' && 'bg-destructive/10')}>
											<td class="text-muted-foreground w-px border-e px-2 text-end tabular-nums select-none max-md:hidden">{l.old ?? ''}</td>
											<td class="text-muted-foreground w-px border-e px-2 text-end tabular-nums select-none">{l.new ?? l.old ?? ''}</td>
											<td class="px-3 whitespace-pre"><span class={cn('inline-block w-3 select-none', l.kind === 'add' ? 'text-good' : l.kind === 'del' ? 'text-destructive' : 'text-transparent')} aria-hidden="true">{l.kind === 'add' ? '+' : l.kind === 'del' ? '−' : ' '}</span><span class="sr-only">{l.kind === 'add' ? 'Added: ' : l.kind === 'del' ? 'Removed: ' : ''}</span>{l.text}</td>
										</tr>
									{/if}
								{/each}
							</tbody>
						</table>
					</div>
				{/if}
			{/if}
		</section>
	{/each}
	{#if cut}
		<p class="text-muted-foreground text-sm">The rest of the changes are too big to show here. The commits are all in the review.</p>
	{/if}
</div>
