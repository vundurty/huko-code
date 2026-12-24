<script lang="ts">
	import { page } from '$app/state';
	import PageHeader from '#lib/components/PageHeader.svelte';
	import FolderAccess from '#lib/components/FolderAccess.svelte';
	import ProjectPeople from '#lib/components/ProjectPeople.svelte';
	import ProjectSettings from '#lib/components/ProjectSettings.svelte';
	import { api, type Person, type ProjectDetail, type Role } from '#lib/api.ts';
	import * as Tabs from '#lib/components/ui/tabs/index.ts';
	import MessagesSquare from '@lucide/svelte/icons/messages-square';
	import SquareTerminal from '@lucide/svelte/icons/square-terminal';
	import { Button } from '#lib/components/ui/button/index.ts';
	import { editorHref } from '#lib/workspace.ts';

	const id = $derived(Number(page.params.id));
	let project = $state<ProjectDetail | null>(null);
	let roles = $state<Role[]>([]);
	let people = $state<Person[]>([]);
	let error = $state('');
	let tab = $state('access');

	async function load() {
		try {
			const [p, r, pp] = await Promise.all([
				api<ProjectDetail>(`/projects/${id}`),
				api<{ roles: Role[] }>('/roles'),
				api<{ people: Person[] }>('/people'),
			]);
			project = p;
			roles = r.roles;
			people = pp.people;
		} catch (e) {
			error = (e as Error).message;
		}
	}
	$effect(() => {
		if (id) load();
	});
</script>

<svelte:head><title>{project?.name ?? 'Project'} · huko {'{c}'}ode</title></svelte:head>

<PageHeader title={project?.name ?? ' '} description={project ? `github.com/${project.repo}` : ''} back={{ href: '/', label: 'Projects' }}>
	{#snippet actions()}
		{#if project}
			<Button href="/projects/{id}/chat" variant="outline"><MessagesSquare /> Chat</Button>
			<Button href={editorHref(id, 'project')} class="max-md:hidden"><SquareTerminal /> Open in VS Code</Button>
		{/if}
	{/snippet}
</PageHeader>

<div class="p-4 md:p-6">
	{#if error}
		<p class="text-destructive text-sm">{error}</p>
	{:else if project}
		<Tabs.Root bind:value={tab}>
			<Tabs.List>
				<Tabs.Trigger value="access">Folder access</Tabs.Trigger>
				<Tabs.Trigger value="people">People ({project.members.length})</Tabs.Trigger>
				<Tabs.Trigger value="settings">Settings</Tabs.Trigger>
			</Tabs.List>
			<Tabs.Content value="access" class="pt-4">
				{#key project.members.map((m) => `${m.id}:${m.role_id}`).join()}
					<FolderAccess projectId={project.id} members={project.members} {roles} />
				{/key}
			</Tabs.Content>
			<Tabs.Content value="people" class="pt-4">
				<ProjectPeople projectId={project.id} members={project.members} {roles} {people} onchange={load} />
			</Tabs.Content>
			<Tabs.Content value="settings" class="pt-4">
				<ProjectSettings {project} onchange={load} />
			</Tabs.Content>
		</Tabs.Root>
	{/if}
</div>
