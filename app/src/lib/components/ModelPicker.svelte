<script lang="ts">
	// Pick models from a provider's list to turn on. Providers can list
	// hundreds (OpenRouter), so there's a search box.
	import { Button } from '#lib/components/ui/button/index.ts';
	import { Checkbox } from '#lib/components/ui/checkbox/index.ts';
	import { Input } from '#lib/components/ui/input/index.ts';

	let {
		available,
		already = [],
		busy = false,
		onpick,
		oncancel,
		cancelLabel = 'Cancel',
	}: {
		available: string[];
		already?: string[];
		busy?: boolean;
		onpick: (chosen: string[]) => void;
		oncancel: () => void;
		cancelLabel?: string;
	} = $props();

	let query = $state('');
	let chosen = $state<string[]>([]);
	const left = $derived(available.filter((m) => !already.includes(m)));
	const shown = $derived(left.filter((m) => m.toLowerCase().includes(query.trim().toLowerCase())));
	const toggle = (m: string, on: boolean) => (chosen = on ? [...chosen, m] : chosen.filter((x) => x !== m));
</script>

<div class="grid min-w-0 gap-3">
	{#if left.length > 8}
		<Input placeholder="Search {left.length} models" bind:value={query} aria-label="Search models" />
	{/if}
	<div class="max-h-72 min-w-0 overflow-y-auto rounded-md border">
		{#each shown as m (m)}
			<label class="hover:bg-muted flex min-w-0 items-center gap-2.5 border-b px-3 py-2 text-sm last:border-b-0">
				<Checkbox checked={chosen.includes(m)} onCheckedChange={(v) => toggle(m, !!v)} />
				<span class="min-w-0 truncate font-mono text-[13px]">{m}</span>
			</label>
		{:else}
			<p class="text-muted-foreground p-3 text-sm">
				{left.length === 0 ? 'Every model this key offers is already on.' : 'No model matches.'}
			</p>
		{/each}
	</div>
	<div class="flex flex-wrap justify-end gap-2">
		<Button variant="outline" onclick={oncancel} disabled={busy}>{cancelLabel}</Button>
		<Button onclick={() => onpick(chosen)} disabled={busy || chosen.length === 0}>
			{busy ? 'Turning on…' : chosen.length > 1 ? `Turn on ${chosen.length} models` : 'Turn on'}
		</Button>
	</div>
</div>
