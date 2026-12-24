<script lang="ts">
	// The owner's view of the machine: memory and disk, given vs used, and
	// Code's share of them (the most the owner lets Code use). Refreshes on
	// its own.
	import { toast } from 'svelte-sonner';
	import MemoryStick from '@lucide/svelte/icons/memory-stick';
	import HardDrive from '@lucide/svelte/icons/hard-drive';
	import TriangleAlert from '@lucide/svelte/icons/triangle-alert';
	import SlidersHorizontal from '@lucide/svelte/icons/sliders-horizontal';
	import * as Card from '#lib/components/ui/card/index.ts';
	import * as Dialog from '#lib/components/ui/dialog/index.ts';
	import { Button } from '#lib/components/ui/button/index.ts';
	import { Input } from '#lib/components/ui/input/index.ts';
	import { Label } from '#lib/components/ui/label/index.ts';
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

	// What Code has taken of its memory share: its services as they are now,
	// plus the full limit of everything open (that's what the share counts).
	const taken = $derived(s?.using ? s.using.core_mb + s.using.committed_mb : 0);
	const rows = $derived.by(() => {
		if (!s) return [];
		const out = [];
		if (s.ram) {
			const share = s.share.memory_mb;
			out.push({
				icon: MemoryStick,
				label: 'Memory',
				used: share ? taken : s.ram.used_mb,
				total: share || s.ram.total_mb,
				server: share ? s.ram : null,
			});
		}
		if (s.disk) {
			const share = s.share.disk_mb;
			out.push({
				icon: HardDrive,
				label: 'Disk',
				used: share ? (s.using?.disk_mb ?? 0) : s.disk.used_mb,
				total: share || s.disk.total_mb,
				server: share ? s.disk : null,
			});
		}
		return out.map((r) => ({ ...r, p: pct(r.used, r.total) }));
	});
	const each = $derived(s?.code?.workspace_memory_mb ?? 0);
	// With a memory share, it decides how many workspaces fit.
	const room = $derived(s?.share.memory_mb && each ? Math.max(0, Math.floor((s.share.memory_mb - taken) / each)) : null);
	const tight = $derived(
		room !== null ? room === 0 : !!s?.ram && each > 0 && s.ram.total_mb - s.ram.used_mb < each,
	);

	// Code's share dialog.
	let open = $state(false);
	// Number boxes: Svelte gives a number, or null when empty.
	let memory = $state<number | string | null>(null);
	let disk = $state<number | string | null>(null);
	let saving = $state(false);
	const asGb = (mb: number) => (mb ? Math.round((mb / 1024) * 10) / 10 : null);
	function edit() {
		if (!s) return;
		memory = asGb(s.share.memory_mb);
		disk = asGb(s.share.disk_mb);
		open = true;
	}
	const num = (v: number | string | null) => (v === null || v === '' ? null : Number(v));
	async function save(e: SubmitEvent) {
		e.preventDefault();
		saving = true;
		try {
			s = await api<Server>('/server/share', { body: { memory_gb: num(memory), disk_gb: num(disk) } });
			open = false;
			toast.success("Saved Code's share");
		} catch (err) {
			toast.error((err as Error).message);
		} finally {
			saving = false;
		}
	}
</script>

{#if s && rows.length}
	<!-- Phones: no frame, just the rows (like the rest of the console there). -->
	<Card.Root class="gap-4 max-md:rounded-none max-md:bg-transparent max-md:py-0 max-md:ring-0 max-md:[--card-spacing:0]">
		<Card.Header class="flex items-center justify-between gap-3">
			<Card.Title>Server</Card.Title>
			<Button size="sm" variant="outline" onclick={edit}><SlidersHorizontal /> Code's share</Button>
		</Card.Header>
		<Card.Content class="grid gap-4">
			{#each rows as r (r.label)}
				<div class="grid gap-1.5">
					<div class="flex flex-wrap items-baseline justify-between gap-x-3 text-sm">
						<span class="inline-flex items-center gap-2 font-medium"><r.icon class="text-muted-foreground size-4" /> {r.label}</span>
						<span class="text-muted-foreground tabular-nums">
							{#if r.server}Code: {gb(r.used)} of its {gb(r.total)}{:else}{gb(r.used)} of {gb(r.total)} used · {gb(r.total - r.used)} free{/if}
						</span>
					</div>
					<div class="bg-muted h-2 overflow-hidden rounded-full" role="meter" aria-label="{r.label} used" aria-valuemin={0} aria-valuemax={100} aria-valuenow={r.p}>
						<div class="h-full rounded-full transition-all {tone(r.p)}" style="width: {r.p}%"></div>
					</div>
					{#if r.server}
						<span class="text-muted-foreground text-xs tabular-nums">Whole server: {gb(r.server.used_mb)} of {gb(r.server.total_mb)} used</span>
					{/if}
				</div>
			{/each}
			{#if s.code}
				<p class="text-muted-foreground flex flex-wrap gap-x-2 text-sm">
					{#if room !== null}
						<span>{s.code.workspaces_running} {s.code.workspaces_running === 1 ? 'workspace' : 'workspaces'} open · room for {room} more ({gb(each)} each)</span>
					{:else}
						<span>{s.code.workspaces_running} of {s.code.workspaces_max} workspaces open{#if each}{' '}(up to {gb(each)} each){/if}{#if s.code.workspaces_running}, using {gb(s.code.workspaces_used_mb)}{/if}</span>
					{/if}
					<span class="max-md:hidden" aria-hidden="true">·</span>
					<span>{s.code.previews_running} of {s.code.previews_max} previews{#if s.code.preview_memory_mb}{' '}(up to {gb(s.code.preview_memory_mb)} each){/if}</span>
				</p>
			{/if}
			{#if tight}
				<p class="text-warn inline-flex items-center gap-2 text-sm"><TriangleAlert class="size-4 shrink-0" /> Not enough {room !== null ? "room in Code's share" : 'free memory'} for another workspace.</p>
			{/if}
		</Card.Content>
	</Card.Root>

	<Dialog.Root bind:open>
		<Dialog.Content class="sm:max-w-md">
			<form onsubmit={save} class="grid gap-4">
				<Dialog.Header>
					<Dialog.Title>Code's share of this server</Dialog.Title>
					<Dialog.Description>The most Code may use. Leave a box empty for the whole server.</Dialog.Description>
				</Dialog.Header>
				<div class="grid gap-2">
					<Label for="share-mem">Memory, GB</Label>
					<Input id="share-mem" type="number" inputmode="decimal" min="1" step="0.5" placeholder="Whole server" bind:value={memory} />
					{#if s.ram}<span class="text-muted-foreground text-xs">This server has {gb(s.ram.total_mb)}.</span>{/if}
				</div>
				<div class="grid gap-2">
					<Label for="share-disk">Disk, GB</Label>
					<Input id="share-disk" type="number" inputmode="decimal" min="10" step="1" placeholder="Whole server" bind:value={disk} />
					{#if s.disk}<span class="text-muted-foreground text-xs">This server has {gb(s.disk.total_mb)}.</span>{/if}
				</div>
				<Dialog.Footer>
					<Button type="button" variant="outline" onclick={() => (open = false)}>Cancel</Button>
					<Button type="submit" disabled={saving}>Save</Button>
				</Dialog.Footer>
			</form>
		</Dialog.Content>
	</Dialog.Root>
{/if}
