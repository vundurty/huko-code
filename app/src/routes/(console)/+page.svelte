<script lang="ts">
	import Plus from '@lucide/svelte/icons/plus';
	import FolderGit2 from '@lucide/svelte/icons/folder-git-2';
	import MessagesSquare from '@lucide/svelte/icons/messages-square';
	import SquareTerminal from '@lucide/svelte/icons/square-terminal';
	import TriangleAlert from '@lucide/svelte/icons/triangle-alert';
	import ShieldCheck from '@lucide/svelte/icons/shield-check';
	import * as Alert from '#lib/components/ui/alert/index.ts';
	import PageHeader from '#lib/components/PageHeader.svelte';
	import { api, type Project } from '#lib/api.ts';
	import { Badge } from '#lib/components/ui/badge/index.ts';
	import { Button } from '#lib/components/ui/button/index.ts';
	import * as Table from '#lib/components/ui/table/index.ts';
	import { ago } from '#lib/format.ts';
	import { session } from '#lib/session.svelte.ts';
	import { editorHref } from '#lib/workspace.ts';
	import * as Tooltip from '#lib/components/ui/tooltip/index.ts';

	let projects = $state<Project[] | null>(null);
	let error = $state('');
	api<{ projects: Project[] }>('/projects')
		.then((r) => (projects = r.projects))
		.catch((e) => (error = e.message));
	const owner = $derived(session.me?.owner ?? false);

</script>

<svelte:head><title>Projects · huko {'{c}'}ode</title></svelte:head>

<PageHeader title="Projects" description={owner ? 'Repositories this server works on' : 'Projects you were added to'}>
	{#snippet actions()}
		{#if owner}<Button href="/projects/new"><Plus /> <span class="max-md:hidden">Add from GitHub</span><span class="md:hidden">Add</span></Button>{/if}
	{/snippet}
</PageHeader>

<div class="grid gap-4 p-4 md:p-6">
	{#if owner && session.me && !session.me.two_step}
		<Alert.Root>
			<ShieldCheck />
			<Alert.Title>Turn on two-step sign-in</Alert.Title>
			<Alert.Description>
				<span>You hold the keys to every project here. <a href="/account" class="text-link font-medium underline-offset-4 hover:underline">Set it up</a> in a minute.</span>
			</Alert.Description>
		</Alert.Root>
	{/if}
	{#if error}
		<p class="text-destructive text-sm">{error}</p>
	{:else if projects && projects.length === 0}
		<div class="flex flex-col items-center gap-3 rounded-lg border border-dashed px-6 py-16 text-center">
			<FolderGit2 class="text-muted-foreground size-8" />
			<h2 class="text-lg">No projects yet</h2>
			{#if owner}
				<p class="text-muted-foreground max-w-sm text-sm">Add a private repository from GitHub. The server keeps its own copy, and you decide who sees which folders.</p>
				<Button href="/projects/new"><Plus /> Add from GitHub</Button>
			{:else}
				<p class="text-muted-foreground max-w-sm text-sm">The owner hasn't added you to a project yet.</p>
			{/if}
		</div>
	{:else if projects}
		<div class="rounded-lg border max-md:-mx-4 max-md:rounded-none max-md:border-x-0">
			<Table.Root>
				<Table.Header class="max-md:hidden">
					<Table.Row>
						<Table.Head class="w-[34%]">Project</Table.Head>
						<Table.Head>Branch</Table.Head>
						<Table.Head>{owner ? 'People' : 'Your role'}</Table.Head>
						<Table.Head>Synced with GitHub</Table.Head>
						<Table.Head class="text-end"><span class="sr-only">Actions</span></Table.Head>
					</Table.Row>
				</Table.Header>
				<Table.Body>
					{#each projects as p (p.id)}
						<Table.Row>
							<Table.Cell class="max-md:ps-4 max-md:py-3">
								<div class="grid">
									{#if owner}
										<a href="/projects/{p.id}" class="font-medium hover:underline">{p.name}</a>
									{:else}
										<span class="font-medium">{p.name}</span>
									{/if}
									<span class="text-muted-foreground font-mono text-xs max-md:hidden">github.com/{p.repo}</span>
									<span class="text-muted-foreground text-xs md:hidden">
										{p.branch} · {owner ? `${p.members} ${p.members === 1 ? 'person' : 'people'}` : p.my_role}{#if p.sync_error}{' · '}<span class="text-warn">couldn't sync</span>{/if}
									</span>
								</div>
							</Table.Cell>
							<Table.Cell class="max-md:hidden"><Badge variant="outline" class="font-mono">{p.branch}</Badge></Table.Cell>
							<Table.Cell class="max-md:hidden">
								{#if owner}{p.members}{:else}<Badge variant="secondary">{p.my_role}</Badge>{/if}
							</Table.Cell>
							<Table.Cell class="max-md:hidden">
								{#if p.sync_error}
									<span class="text-warn inline-flex items-center gap-1.5 text-sm" title={p.sync_error}><TriangleAlert class="size-4" /> Couldn't sync</span>
								{:else}
									<span class="text-muted-foreground text-sm">{ago(p.synced)}</span>
								{/if}
							</Table.Cell>
							<Table.Cell class="max-md:pe-4">
								<div class="flex justify-end gap-2">
									{#if owner}
										<Button href="/projects/{p.id}" variant="outline" size="sm" class="max-md:hidden">Folder access</Button>
									{/if}
									{#if p.can_chat}
										<!-- Phones get chat only, so it's the one button there. -->
										<Button size="sm" variant={p.can_open ? 'outline' : 'default'} href="/projects/{p.id}/chat">
											<MessagesSquare /> Chat
										</Button>
									{/if}
									{#if p.can_open}
										<Button size="sm" href={editorHref(p.id)} class="max-md:hidden">
											<SquareTerminal /> Open in VS Code
										</Button>
									{:else if !p.can_chat}
										<Tooltip.Root>
											<Tooltip.Trigger>
												{#snippet child({ props })}
													<span {...props} class="max-md:hidden"><Button size="sm" disabled><SquareTerminal /> Open in VS Code</Button></span>
												{/snippet}
											</Tooltip.Trigger>
											<Tooltip.Content class="max-w-64">{p.why_not}</Tooltip.Content>
										</Tooltip.Root>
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
