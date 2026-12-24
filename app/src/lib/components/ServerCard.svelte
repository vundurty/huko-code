<script lang="ts">
	// The owner's view of the machine: memory and disk, given vs used, and
	// what Code's workspaces and previews take of it. Refreshes on its own.
	import MemoryStick from '@lucide/svelte/icons/memory-stick';
	import HardDrive from '@lucide/svelte/icons/hard-drive';
	import TriangleAlert from '@lucide/svelte/icons/triangle-alert';
	import * as Card from '#lib/components/ui/card/index.ts';
	import { api, type Server } from '#lib/api.ts';
	import { gb } from '#lib/format.ts';

	let s = $state<Server | null>(null);
	const load = () =>
		api<Server>('/server')
			.then((d) => (s = d))
			.catch(() => {});
	load();
	$effect(() => {
		const t = setInterval(load, 10000);
		return () => clearInterval(t);
	});

	const pct = (used: number, total: number) => (total > 0 ? Math.min(100, Math.round((used / total) * 100)) : 0);
	const tone = (p: number) => (p >= 95 ? 'bg-destructive' : p >= 85 ? 'bg-warn' : 'bg-primary');
	const rows = $derived(
		s
			? [
					s.ram && { icon: MemoryStick, label: 'Memory', used: s.ram.used_mb, total: s.ram.total_mb },
					s.disk && { icon: HardDrive, label: 'Disk', used: s.disk.used_mb, total: s.disk.total_mb },
				]
					.filter((r) => !!r)
					.map((r) => ({ ...r, p: pct(r.used, r.total) }))
			: [],
	);
	// Room for one more workspace?
	const tight = $derived(
		!!s?.ram && !!s.code && s.code.workspace_memory_mb > 0 && s.ram.total_mb - s.ram.used_mb < s.code.workspace_memory_mb,
	);
</script>

{#if s && rows.length}
	<!-- Phones: no frame, just the rows (like the rest of the console there). -->
	<Card.Root class="gap-4 max-md:rounded-none max-md:bg-transparent max-md:py-0 max-md:ring-0 max-md:[--card-spacing:0]">
		<Card.Header>
			<Card.Title>Server</Card.Title>
		</Card.Header>
		<Card.Content class="grid gap-4">
			{#each rows as r (r.label)}
				<div class="grid gap-1.5">
					<div class="flex items-baseline justify-between gap-3 text-sm">
						<span class="inline-flex items-center gap-2 font-medium"><r.icon class="text-muted-foreground size-4" /> {r.label}</span>
						<span class="text-muted-foreground tabular-nums">{gb(r.used)} of {gb(r.total)} used · {gb(r.total - r.used)} free</span>
					</div>
					<div class="bg-muted h-2 overflow-hidden rounded-full" role="meter" aria-label="{r.label} used" aria-valuemin={0} aria-valuemax={100} aria-valuenow={r.p}>
						<div class="h-full rounded-full transition-all {tone(r.p)}" style="width: {r.p}%"></div>
					</div>
				</div>
			{/each}
			{#if s.code}
				<p class="text-muted-foreground flex flex-wrap gap-x-2 text-sm">
					<span>{s.code.workspaces_running} of {s.code.workspaces_max} workspaces open{#if s.code.workspace_memory_mb}{' '}(up to {gb(s.code.workspace_memory_mb)} each){/if}{#if s.code.workspaces_running}, using {gb(s.code.workspaces_used_mb)}{/if}</span>
					<span class="max-md:hidden" aria-hidden="true">·</span>
					<span>{s.code.previews_running} of {s.code.previews_max} previews{#if s.code.preview_memory_mb}{' '}(up to {gb(s.code.preview_memory_mb)} each){/if}</span>
				</p>
			{/if}
			{#if tight}
				<p class="text-warn inline-flex items-center gap-2 text-sm"><TriangleAlert class="size-4 shrink-0" /> Not enough free memory for another workspace.</p>
			{/if}
		</Card.Content>
	</Card.Root>
{/if}
