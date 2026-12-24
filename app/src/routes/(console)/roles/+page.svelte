<script lang="ts">
	import CopyPlus from '@lucide/svelte/icons/copy-plus';
	import { toast } from 'svelte-sonner';
	import PageHeader from '#lib/components/PageHeader.svelte';
	import { api, LEVELS, type Level, type Role, type Switches } from '#lib/api.ts';
	import { Badge } from '#lib/components/ui/badge/index.ts';
	import { Button } from '#lib/components/ui/button/index.ts';
	import * as Card from '#lib/components/ui/card/index.ts';
	import * as Dialog from '#lib/components/ui/dialog/index.ts';
	import { Input } from '#lib/components/ui/input/index.ts';
	import { Label } from '#lib/components/ui/label/index.ts';
	import * as Select from '#lib/components/ui/select/index.ts';
	import { Switch } from '#lib/components/ui/switch/index.ts';
	import { cn } from '#lib/utils.ts';

	let roles = $state<Role[]>([]);
	let selected = $state<number | null>(null);
	let draft = $state<{ name: string; switches: Switches; default_level: Level } | null>(null);
	let saved = $state('');
	let busy = $state(false);

	const SWITCHES: { key: keyof Switches; label: string; hint: string }[] = [
		{ key: 'editor', label: 'Open the editor', hint: 'VS Code in the browser, with their AI agent inside' },
		{ key: 'terminal', label: 'Use the terminal', hint: 'A shell in their own workspace, which has no internet' },
		{ key: 'review', label: 'Send work for review', hint: 'Their changes go to you or a maintainer' },
		{ key: 'merge', label: 'Merge to main', hint: 'Approve and merge without someone else checking' },
		{ key: 'push', label: 'Push branches to GitHub', hint: 'Off: only merged work reaches GitHub, pushed by the server' },
		{ key: 'files', label: 'Download and upload files', hint: 'Off: they can’t save files out of the editor' },
		{ key: 'see_all', label: 'Sees the whole project', hint: 'Folder rules don’t apply to them' },
		{ key: 'manage_people', label: 'Manage people on their projects', hint: 'Add and remove people where they have this role' },
		{ key: 'chat_only', label: 'Chat-only', hint: 'Never sees code: works only by chatting, with filtered replies' },
	];
	const locked = (k: keyof Switches, s: Switches) =>
		s.chat_only && ['editor', 'terminal', 'files', 'push', 'see_all'].includes(k);

	async function load(keep?: number) {
		roles = (await api<{ roles: Role[] }>('/roles')).roles;
		select(keep ?? selected ?? roles[0]?.id);
	}
	function select(id: number | undefined) {
		const r = roles.find((x) => x.id === id) ?? roles[0];
		if (!r) return;
		selected = r.id;
		draft = { name: r.name, switches: { ...r.switches }, default_level: r.default_level };
		saved = JSON.stringify(draft);
	}
	load();

	const role = $derived(roles.find((r) => r.id === selected));
	const dirty = $derived(draft !== null && JSON.stringify(draft) !== saved);

	async function save() {
		if (!draft || !role) return;
		busy = true;
		try {
			await api(`/roles/${role.id}`, { method: 'PUT', body: { ...draft, name: role.builtin ? null : draft.name } });
			toast.success('Role saved');
			await load(role.id);
		} catch (e) {
			toast.error((e as Error).message);
		} finally {
			busy = false;
		}
	}

	let copying = $state(false);
	let copyName = $state('');
	async function copy(e: SubmitEvent) {
		e.preventDefault();
		if (!role) return;
		try {
			const r = await api<{ id: number }>('/roles', { body: { from: role.id, name: copyName } });
			copying = false;
			toast.success(`${copyName} made`);
			await load(r.id);
		} catch (err) {
			toast.error((err as Error).message);
		}
	}
	async function remove() {
		if (!role) return;
		try {
			await api(`/roles/${role.id}`, { method: 'DELETE' });
			toast.success(`${role.name} deleted`);
			selected = null;
			await load();
		} catch (e) {
			toast.error((e as Error).message);
		}
	}
</script>

<svelte:head><title>Roles · huko {'{c}'}ode</title></svelte:head>

<PageHeader title="Roles" description="A role is a set of switches. Copy one to make your own.">
	{#snippet actions()}
		<Button variant="outline" disabled={!role} onclick={() => ((copyName = role ? `${role.name} copy` : ''), (copying = true))}><CopyPlus /> Copy<span class="max-md:hidden"> role</span></Button>
	{/snippet}
</PageHeader>

<div class="grid gap-6 p-4 md:grid-cols-[240px_minmax(0,1fr)] md:p-6">
	<nav aria-label="Roles" class="grid content-start gap-1">
		{#each roles as r (r.id)}
			<button
				type="button"
				onclick={() => select(r.id)}
				aria-current={r.id === selected}
				class={cn('hover:bg-muted flex items-center justify-between rounded-md px-3 py-2 text-start text-sm', r.id === selected && 'bg-muted font-medium')}
			>
				<span class="truncate">{r.name}</span>
				<span class="text-muted-foreground text-xs">{r.members}</span>
			</button>
		{/each}
	</nav>

	{#if role && draft}
		<Card.Root class="max-w-3xl">
			<Card.Header>
				<div class="flex flex-wrap items-center gap-2">
					{#if role.builtin}
						<Card.Title class="text-lg">{role.name}</Card.Title>
						<Badge variant="secondary">Ready-made</Badge>
					{:else}
						<Input bind:value={draft.name} aria-label="Role name" class="h-9 max-w-xs text-base font-medium" />
						{#if role.copied_from}<span class="text-muted-foreground text-xs">Copied from {role.copied_from}</span>{/if}
					{/if}
				</div>
				<Card.Description>{role.members} {role.members === 1 ? 'person has' : 'people have'} this role on a project.</Card.Description>
			</Card.Header>
			<Card.Content class="grid gap-0 divide-y p-0">
				{#each SWITCHES as s (s.key)}
					<label class="flex items-center gap-4 px-6 py-3">
						<span class="grid flex-1 gap-0.5">
							<span class="text-sm font-medium">{s.label}</span>
							<span class="text-muted-foreground text-xs">{s.hint}</span>
						</span>
						<Switch
							checked={draft.switches[s.key] && !locked(s.key, draft.switches)}
							disabled={locked(s.key, draft.switches)}
							onCheckedChange={(v) => draft && (draft.switches = { ...draft.switches, [s.key]: v })}
						/>
					</label>
				{/each}
				<div class="flex flex-wrap items-center gap-4 px-6 py-4">
					<span class="grid flex-1 gap-0.5">
						<span class="text-sm font-medium">New folders start as</span>
						<span class="text-muted-foreground text-xs">For folders with no rule. Set rules per project in Folder access.</span>
					</span>
					<Select.Root type="single" value={draft.default_level} onValueChange={(v) => draft && (draft.default_level = v as Level)}>
						<Select.Trigger class="w-36">{draft.default_level}</Select.Trigger>
						<Select.Content>
							{#each LEVELS as l (l)}<Select.Item value={l} label={l}>{l}</Select.Item>{/each}
						</Select.Content>
					</Select.Root>
				</div>
			</Card.Content>
			<Card.Footer class="flex flex-wrap gap-2 border-t pt-4">
				<Button onclick={save} disabled={!dirty || busy}>{busy ? 'Saving…' : 'Save role'}</Button>
				<Button variant="outline" onclick={() => select(role.id)} disabled={!dirty}>Discard</Button>
				{#if !role.builtin}
					<Button variant="destructive" class="ms-auto" onclick={remove}>Delete role</Button>
				{/if}
			</Card.Footer>
		</Card.Root>
	{/if}
</div>

<Dialog.Root bind:open={copying}>
	<Dialog.Content class="sm:max-w-sm">
		<form class="grid gap-4" onsubmit={copy}>
			<Dialog.Header>
				<Dialog.Title>Copy {role?.name}</Dialog.Title>
				<Dialog.Description>The new role starts with the same switches.</Dialog.Description>
			</Dialog.Header>
			<div class="grid gap-2">
				<Label for="cname">Name</Label>
				<Input id="cname" bind:value={copyName} placeholder="Frontend freelancer" required />
			</div>
			<Dialog.Footer>
				<Button type="button" variant="outline" onclick={() => (copying = false)}>Cancel</Button>
				<Button type="submit" disabled={!copyName.trim()}>Make role</Button>
			</Dialog.Footer>
		</form>
	</Dialog.Content>
</Dialog.Root>
