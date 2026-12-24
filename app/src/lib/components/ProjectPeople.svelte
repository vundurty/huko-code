<script lang="ts">
	// Who's on one project, and with which role.
	import UserPlus from '@lucide/svelte/icons/user-plus';
	import X from '@lucide/svelte/icons/x';
	import { toast } from 'svelte-sonner';
	import { api, type Member, type Person, type Role } from '#lib/api.ts';
	import * as Avatar from '#lib/components/ui/avatar/index.ts';
	import { Button } from '#lib/components/ui/button/index.ts';
	import * as Select from '#lib/components/ui/select/index.ts';
	import * as Table from '#lib/components/ui/table/index.ts';
	import { initials } from '#lib/format.ts';

	let {
		projectId,
		members,
		roles,
		people,
		onchange,
	}: { projectId: number; members: Member[]; roles: Role[]; people: Person[]; onchange: () => void } = $props();

	const others = $derived(people.filter((p) => !p.owner && !members.some((m) => m.id === p.id)));
	let addWho = $state('');
	let addRole = $state('');
	const roleName = (id: string) => roles.find((r) => String(r.id) === id)?.name ?? 'Role';

	async function set(person: number, role: number | null) {
		try {
			await api(`/people/${person}/project`, { method: 'PUT', body: { project_id: projectId, role_id: role } });
			onchange();
		} catch (e) {
			toast.error((e as Error).message);
		}
	}
	async function add() {
		await set(Number(addWho), Number(addRole));
		addWho = '';
	}
</script>

<div class="grid gap-4">
	<div class="rounded-lg border max-md:-mx-4 max-md:rounded-none max-md:border-x-0">
		<Table.Root>
			<Table.Header class="max-md:hidden">
				<Table.Row>
					<Table.Head>Person</Table.Head>
					<Table.Head class="w-64">Role on this project</Table.Head>
					<Table.Head class="w-12"><span class="sr-only">Remove</span></Table.Head>
				</Table.Row>
			</Table.Header>
			<Table.Body>
				{#each members as m (m.id)}
					<Table.Row>
						<Table.Cell class="max-md:ps-4">
							<div class="flex items-center gap-2.5">
								<Avatar.Root class="size-7"><Avatar.Fallback class="text-xs">{initials(m.name)}</Avatar.Fallback></Avatar.Root>
								<div class="grid leading-tight">
									<span class="font-medium">{m.name}</span>
									<span class="text-muted-foreground text-xs">@{m.username}</span>
								</div>
							</div>
						</Table.Cell>
						<Table.Cell>
							<Select.Root type="single" value={String(m.role_id)} onValueChange={(v) => set(m.id, Number(v))}>
								<Select.Trigger class="w-full max-md:w-40 max-md:ms-auto">{m.role}</Select.Trigger>
								<Select.Content>
									{#each roles as r (r.id)}<Select.Item value={String(r.id)} label={r.name}>{r.name}</Select.Item>{/each}
								</Select.Content>
							</Select.Root>
						</Table.Cell>
						<Table.Cell class="max-md:pe-3">
							<Button variant="ghost" size="icon-sm" aria-label="Take {m.name} off this project" onclick={() => set(m.id, null)}><X /></Button>
						</Table.Cell>
					</Table.Row>
				{:else}
					<Table.Row>
						<Table.Cell colspan={3} class="text-muted-foreground py-8 text-center">Nobody yet besides you. Add people below, or invite someone from People.</Table.Cell>
					</Table.Row>
				{/each}
			</Table.Body>
		</Table.Root>
	</div>

	<div class="flex flex-wrap items-center gap-2 max-md:grid max-md:grid-cols-2">
		<Select.Root type="single" bind:value={addWho}>
			<Select.Trigger class="w-60 max-md:w-full" disabled={!others.length}>
				{others.find((p) => String(p.id) === addWho)?.name ?? (others.length ? 'Add someone' : "Everyone's here")}
			</Select.Trigger>
			<Select.Content>
				{#each others as p (p.id)}<Select.Item value={String(p.id)} label={p.name}>{p.name}</Select.Item>{/each}
			</Select.Content>
		</Select.Root>
		<Select.Root type="single" bind:value={addRole}>
			<Select.Trigger class="w-52 max-md:w-full">{addRole ? roleName(addRole) : 'Role'}</Select.Trigger>
			<Select.Content>
				{#each roles as r (r.id)}<Select.Item value={String(r.id)} label={r.name}>{r.name}</Select.Item>{/each}
			</Select.Content>
		</Select.Root>
		<Button variant="outline" class="max-md:col-span-2" disabled={!addWho || !addRole} onclick={add}><UserPlus /> Add to project</Button>
		<Button variant="link" class="max-md:col-span-2" href="/people">Invite someone new</Button>
	</div>
</div>
