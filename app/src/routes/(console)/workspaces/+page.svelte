<script lang="ts">
	import { toast } from 'svelte-sonner';
	import SquareTerminal from '@lucide/svelte/icons/square-terminal';
	import PageHeader from '#lib/components/PageHeader.svelte';
	import ServerCard from '#lib/components/ServerCard.svelte';
	import { api, type Workspace, type Workspaces } from '#lib/api.ts';
	import { Badge } from '#lib/components/ui/badge/index.ts';
	import { Button } from '#lib/components/ui/button/index.ts';
	import * as Dialog from '#lib/components/ui/dialog/index.ts';
	import * as Table from '#lib/components/ui/table/index.ts';
	import { ago } from '#lib/format.ts';
	import { session } from '#lib/session.svelte.ts';
	import { editorHref } from '#lib/workspace.ts';

	let data = $state<Workspaces | null>(null);
	let error = $state('');
	const load = () =>
		api<Workspaces>('/workspaces')
			.then((d) => (data = d))
			.catch((e) => (error = e.message));
	load();
	$effect(() => {
		const t = setInterval(load, 5000);
		return () => clearInterval(t);
	});

	const owner = $derived(session.me?.owner ?? false);
	const running = $derived(data?.workspaces.filter((w) => w.running).length ?? 0);
	let busy = $state<number | null>(null);

	async function stop(w: Workspace) {
		busy = w.id;
		try {
			await api(`/workspaces/${w.id}/stop`, { method: 'POST' });
			toast.success(`Stopped ${w.mine ? 'your' : `${w.user}'s`} ${w.project} workspace`);
		} catch (err) {
			toast.error((err as Error).message);
		} finally {
			busy = null;
			load();
		}
	}
	let deleting = $state<Workspace | null>(null);
	async function remove() {
		if (!deleting) return;
		const w = deleting;
		deleting = null;
		busy = w.id;
		try {
			await api(`/workspaces/${w.id}/reset`, { method: 'POST' });
			toast.success(`Deleted your ${w.project} workspace`);
		} catch (err) {
			toast.error((err as Error).message);
		} finally {
			busy = null;
			load();
		}
	}
</script>

<svelte:head><title>Workspaces · huko {'{c}'}ode</title></svelte:head>

<PageHeader
	title="Workspaces"
	description={data?.available
		? `${running}${data.max ? ` of ${data.max}` : ''} running · each stops after ${data.idle_minutes} minutes unused`
		: 'VS Code in the browser, one per person per project'}
/>

<div class="grid gap-4 p-4 md:p-6">
	{#if owner}<ServerCard />{/if}
	{#if error}
		<p class="text-destructive text-sm">{error}</p>
	{:else if data && !data.available}
		<p class="text-muted-foreground text-sm">Workspaces aren't set up on this server.</p>
	{:else if data && data.workspaces.length === 0}
		<div class="flex flex-col items-center gap-3 rounded-lg border border-dashed px-6 py-16 text-center">
			<SquareTerminal class="text-muted-foreground size-8" />
			<h2 class="text-lg">No workspaces yet</h2>
			<p class="text-muted-foreground max-w-sm text-sm">Open a project in VS Code from the Projects page. Your workspace keeps your files between visits.</p>
			<Button href="/">Go to Projects</Button>
		</div>
	{:else if data}
		<div class="rounded-lg border max-md:-mx-4 max-md:rounded-none max-md:border-x-0">
			<Table.Root>
				<Table.Header class="max-md:hidden">
					<Table.Row>
						<Table.Head>Project</Table.Head>
						{#if owner}<Table.Head>Person</Table.Head>{/if}
						<Table.Head>State</Table.Head>
						<Table.Head>Memory</Table.Head>
						<Table.Head>Started</Table.Head>
						<Table.Head class="text-end"><span class="sr-only">Actions</span></Table.Head>
					</Table.Row>
				</Table.Header>
				<Table.Body>
					{#each data.workspaces as w (w.id)}
						<Table.Row>
							<Table.Cell class="max-md:ps-4 max-md:py-3">
								<span class="font-medium">{w.project}</span>
								<span class="text-muted-foreground block text-xs md:hidden">{owner ? `${w.mine ? 'You' : w.user} · ` : ''}{w.memory_mb != null ? `${w.memory_mb} MB` : w.running ? 'starting' : 'stopped'}</span>
							</Table.Cell>
							{#if owner}<Table.Cell class="max-md:hidden">{w.mine ? 'You' : w.user}</Table.Cell>{/if}
							<Table.Cell>
								{#if w.ready}<Badge class="bg-good/15 text-good border-transparent">Running</Badge>
								{:else if w.running}<Badge variant="secondary">Starting</Badge>
								{:else}<Badge variant="outline">Stopped</Badge>{/if}
							</Table.Cell>
							<Table.Cell class="text-muted-foreground text-sm max-md:hidden">{w.memory_mb != null ? `${w.memory_mb} MB` : '—'}</Table.Cell>
							<Table.Cell class="text-muted-foreground text-sm max-md:hidden">{w.running && w.started ? ago(w.started) : '—'}</Table.Cell>
							<Table.Cell class="max-md:pe-4">
								<div class="flex justify-end gap-2">
									{#if w.mine}
										<Button size="sm" href={editorHref(w.project_id, 'workspaces')} class="max-md:hidden">Open</Button>
									{/if}
									{#if w.running}
										<Button size="sm" variant="outline" onclick={() => stop(w)} disabled={busy === w.id}>Stop</Button>
									{:else if w.mine}
										<Button size="sm" variant="ghost" class="text-destructive" onclick={() => (deleting = w)} disabled={busy === w.id}>Delete</Button>
									{/if}
								</div>
							</Table.Cell>
						</Table.Row>
					{/each}
				</Table.Body>
			</Table.Root>
		</div>
	{/if}
</div>

<Dialog.Root open={deleting !== null} onOpenChange={(o) => !o && (deleting = null)}>
	<Dialog.Content>
		<Dialog.Header>
			<Dialog.Title>Delete your {deleting?.project} workspace?</Dialog.Title>
			<Dialog.Description>
				Its files go, including saves that weren't sent for review. Next time you open the project you get a fresh copy.
			</Dialog.Description>
		</Dialog.Header>
		<Dialog.Footer>
			<Button variant="outline" onclick={() => (deleting = null)}>Cancel</Button>
			<Button variant="destructive" onclick={remove}>Delete</Button>
		</Dialog.Footer>
	</Dialog.Content>
</Dialog.Root>
