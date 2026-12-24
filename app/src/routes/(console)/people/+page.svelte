<script lang="ts">
	import UserPlus from '@lucide/svelte/icons/user-plus';
	import MoreHorizontal from '@lucide/svelte/icons/more-horizontal';
	import Copy from '@lucide/svelte/icons/copy';
	import { toast } from 'svelte-sonner';
	import PageHeader from '#lib/components/PageHeader.svelte';
	import { api, type Invite, type Person, type Project, type Role } from '#lib/api.ts';
	import * as Avatar from '#lib/components/ui/avatar/index.ts';
	import { Badge } from '#lib/components/ui/badge/index.ts';
	import { Button } from '#lib/components/ui/button/index.ts';
	import { Checkbox } from '#lib/components/ui/checkbox/index.ts';
	import * as Dialog from '#lib/components/ui/dialog/index.ts';
	import * as DropdownMenu from '#lib/components/ui/dropdown-menu/index.ts';
	import { Input } from '#lib/components/ui/input/index.ts';
	import { Label } from '#lib/components/ui/label/index.ts';
	import * as Select from '#lib/components/ui/select/index.ts';
	import * as Table from '#lib/components/ui/table/index.ts';
	import { ago, initials, until } from '#lib/format.ts';

	let people = $state<Person[]>([]);
	let invites = $state<Invite[]>([]);
	let roles = $state<Role[]>([]);
	let projects = $state<Project[]>([]);
	let error = $state('');

	async function load() {
		try {
			const [p, r, pr] = await Promise.all([
				api<{ people: Person[]; invites: Invite[] }>('/people'),
				api<{ roles: Role[] }>('/roles'),
				api<{ projects: Project[] }>('/projects'),
			]);
			people = p.people;
			invites = p.invites;
			roles = r.roles;
			projects = pr.projects;
		} catch (e) {
			error = (e as Error).message;
		}
	}
	load();

	// Inviting
	let inviting = $state(false);
	let name = $state('');
	let role = $state('');
	let chosen = $state<number[]>([]);
	let link = $state('');
	let renewed = $state(false);
	let sending = $state(false);
	function startInvite() {
		name = '';
		role = String(roles.find((r) => r.builtin === 'developer')?.id ?? '');
		chosen = projects.length === 1 ? [projects[0].id] : [];
		link = '';
		renewed = false;
		inviting = true;
	}
	async function invite(e: SubmitEvent) {
		e.preventDefault();
		sending = true;
		try {
			const r = await api<{ token: string }>('/invites', { body: { name, role_id: Number(role), projects: chosen } });
			link = `${location.origin}/join/${r.token}`;
			load();
		} catch (err) {
			toast.error((err as Error).message);
		} finally {
			sending = false;
		}
	}

	// Removing
	let removing = $state<Person | null>(null);
	async function remove() {
		if (!removing) return;
		await api(`/people/${removing.id}`, { method: 'DELETE' });
		toast.success(`${removing.name} removed`);
		removing = null;
		load();
	}
	// For someone who lost their phone and their backup codes.
	let resetting = $state<Person | null>(null);
	async function reset() {
		if (!resetting) return;
		try {
			await api(`/people/${resetting.id}/reset-two-step`, { method: 'POST' });
			toast.success(`Two-step sign-in is off for ${resetting.name}`);
			resetting = null;
			load();
		} catch (err) {
			toast.error((err as Error).message);
		}
	}
	// AI budget: the server's default, no limit, or their own amount.
	let budgeting = $state<Person | null>(null);
	let budgetMode = $state('default');
	let budgetAmount = $state('');
	function startBudget(p: Person) {
		budgetMode = p.budget_cents == null ? 'default' : p.budget_cents < 0 ? 'none' : 'own';
		budgetAmount = p.budget_cents != null && p.budget_cents >= 0 ? String(p.budget_cents / 100) : '';
		budgeting = p;
	}
	async function saveBudget(e: SubmitEvent) {
		e.preventDefault();
		if (!budgeting) return;
		const c = budgetMode === 'default' ? null : budgetMode === 'none' ? -1 : Math.round(Number(budgetAmount) * 100);
		if (budgetMode === 'own' && (!budgetAmount.trim() || !Number.isFinite(c) || (c as number) < 0)) return toast.error('Type a monthly amount in dollars.');
		try {
			await api(`/people/${budgeting.id}/budget`, { method: 'PUT', body: { budget_cents: c } });
			toast.success(`Budget saved for ${budgeting.name}`);
			budgeting = null;
			load();
		} catch (err) {
			toast.error((err as Error).message);
		}
	}
	// Own AI keys in chat-only projects: off unless the owner allows it, since
	// the key's holder can read their provider's request logs (ai.rs).
	let ownKeys = $state<Person | null>(null);
	async function setOwnKeys(p: Person, allowed: boolean) {
		try {
			await api(`/people/${p.id}/own-keys`, { method: 'PUT', body: { allowed } });
			toast.success(allowed ? `${p.name} may use their own keys in chat-only projects` : `${p.name}'s own keys are off in chat-only projects`);
			ownKeys = null;
			load();
		} catch (err) {
			toast.error((err as Error).message);
		}
	}
	const budgetLabel = (c: number | null) => (c == null ? '' : c < 0 ? ' · no AI limit' : ` · AI $${c / 100}/month`);

	const joinLink = (token: string) => `${location.origin}/join/${token}`;
	function copyLink(i: Invite) {
		if (!i.token) return;
		navigator.clipboard.writeText(joinLink(i.token)).then(
			() => toast.success(`Link for ${i.name} copied`),
			() => toast.error("Couldn't copy here. Use ⋯ → Make a new link to see one.")
		);
	}
	// A new link for an invite: the old one stops working (for a link sent to
	// the wrong person, or an invite made before links were kept).
	async function renew(i: Invite) {
		try {
			const r = await api<{ token: string }>(`/invites/${i.id}/link`, { method: 'POST' });
			name = i.name;
			link = `${location.origin}/join/${r.token}`;
			renewed = true;
			inviting = true;
			load();
		} catch (err) {
			toast.error((err as Error).message);
		}
	}
	async function cancel(i: Invite) {
		await api(`/invites/${i.id}`, { method: 'DELETE' });
		toast.success('Invite cancelled');
		load();
	}
</script>

<svelte:head><title>People · huko {'{c}'}ode</title></svelte:head>

<PageHeader title="People" description="Everyone who can log in to this server">
	{#snippet actions()}
		<Button onclick={startInvite}><UserPlus /> Invite</Button>
	{/snippet}
</PageHeader>

<div class="grid gap-8 p-4 md:p-6">
	{#if error}<p class="text-destructive text-sm">{error}</p>{/if}

	<div class="rounded-lg border max-md:-mx-4 max-md:rounded-none max-md:border-x-0">
		<Table.Root>
			<Table.Header class="max-md:hidden">
				<Table.Row>
					<Table.Head class="w-[32%]">Person</Table.Head>
					<Table.Head>Projects and roles</Table.Head>
					<Table.Head class="w-36">Last active</Table.Head>
					<Table.Head class="w-12"><span class="sr-only">Actions</span></Table.Head>
				</Table.Row>
			</Table.Header>
			<Table.Body>
				{#each people as p (p.id)}
					<Table.Row>
						<Table.Cell class="max-md:ps-4 max-md:py-3 max-md:whitespace-normal">
							<div class="flex items-center gap-2.5">
								<Avatar.Root class="size-8">
									<Avatar.Fallback class={p.owner ? 'bg-primary text-primary-foreground text-xs font-semibold' : 'text-xs'}>{initials(p.name)}</Avatar.Fallback>
								</Avatar.Root>
								<div class="grid leading-tight">
									<span class="font-medium">{p.name}</span>
									<span class="text-muted-foreground text-xs">@{p.username}{p.two_step ? ' · two-step on' : ''}{p.owner ? '' : budgetLabel(p.budget_cents)}</span>
								</div>
							</div>
							<div class="mt-2 flex flex-wrap gap-1.5 ps-[42px] md:hidden">
								{#if p.owner}
									<Badge>Owner · everything</Badge>
								{:else if p.projects.length === 0}
									<span class="text-muted-foreground text-xs">No projects yet</span>
								{:else}
									{#each p.projects as pr (pr.id)}
										<a href="/projects/{pr.id}"><Badge variant="secondary">{pr.name} · {pr.role}</Badge></a>
									{/each}
								{/if}
							</div>
						</Table.Cell>
						<Table.Cell class="max-md:hidden">
							{#if p.owner}
								<Badge>Owner · everything</Badge>
							{:else if p.projects.length === 0}
								<span class="text-muted-foreground text-sm">No projects yet</span>
							{:else}
								<div class="flex flex-wrap gap-1.5">
									{#each p.projects as pr (pr.id)}
										<a href="/projects/{pr.id}"><Badge variant="secondary">{pr.name} · {pr.role}</Badge></a>
									{/each}
								</div>
							{/if}
						</Table.Cell>
						<Table.Cell class="text-muted-foreground text-sm max-md:hidden">{ago(p.last_seen)}</Table.Cell>
						<Table.Cell class="align-top max-md:pe-4 max-md:pt-3">
							{#if !p.owner}
								<DropdownMenu.Root>
									<DropdownMenu.Trigger>
										{#snippet child({ props })}
											<Button variant="ghost" size="icon-sm" aria-label="More for {p.name}" {...props}><MoreHorizontal /></Button>
										{/snippet}
									</DropdownMenu.Trigger>
									<DropdownMenu.Content align="end">
										<DropdownMenu.Label>Add to a project from its People tab</DropdownMenu.Label>
										<DropdownMenu.Separator />
										<DropdownMenu.Item onSelect={() => startBudget(p)}>AI budget</DropdownMenu.Item>
										{#if p.own_keys_chat}
											<DropdownMenu.Item onSelect={() => setOwnKeys(p, false)}>Own keys off in chat-only projects</DropdownMenu.Item>
										{:else}
											<DropdownMenu.Item onSelect={() => (ownKeys = p)}>Allow own keys in chat-only projects</DropdownMenu.Item>
										{/if}
										{#if p.two_step}
											<DropdownMenu.Item onSelect={() => (resetting = p)}>Reset two-step sign-in</DropdownMenu.Item>
										{/if}
										<DropdownMenu.Item variant="destructive" onSelect={() => (removing = p)}>Remove {p.name}</DropdownMenu.Item>
									</DropdownMenu.Content>
								</DropdownMenu.Root>
							{/if}
						</Table.Cell>
					</Table.Row>
				{/each}
			</Table.Body>
		</Table.Root>
	</div>

	{#if invites.length}
		<section class="grid gap-3">
			<h2 class="text-base">Invites not used yet</h2>
			<div class="rounded-lg border max-md:-mx-4 max-md:rounded-none max-md:border-x-0">
				<Table.Root>
					<Table.Header class="max-md:hidden">
						<Table.Row>
							<Table.Head>For</Table.Head>
							<Table.Head>Role</Table.Head>
							<Table.Head>Projects</Table.Head>
							<Table.Head>Ends</Table.Head>
							<Table.Head class="w-48"><span class="sr-only">Actions</span></Table.Head>
						</Table.Row>
					</Table.Header>
					<Table.Body>
						{#each invites as i (i.id)}
							<Table.Row>
								<Table.Cell class="max-md:ps-4">
									<span class="font-medium">{i.name}</span>
									<span class="text-muted-foreground block text-xs md:hidden">{i.role} · {until(i.expires)}</span>
								</Table.Cell>
								<Table.Cell class="max-md:hidden">{i.role}</Table.Cell>
								<Table.Cell class="text-muted-foreground text-sm max-md:hidden">{i.projects.join(', ') || 'None'}</Table.Cell>
								<Table.Cell class="text-muted-foreground text-sm max-md:hidden">{until(i.expires)}</Table.Cell>
								<Table.Cell>
									<div class="flex justify-end gap-1">
										{#if i.token}
											<Button variant="outline" size="sm" onclick={() => copyLink(i)}><Copy /> Copy link</Button>
										{:else}
											<Button variant="outline" size="sm" onclick={() => renew(i)}><Copy /> Make a new link</Button>
										{/if}
										<DropdownMenu.Root>
											<DropdownMenu.Trigger>
												{#snippet child({ props })}
													<Button {...props} variant="ghost" size="icon-sm" aria-label="More for {i.name}'s invite"><MoreHorizontal /></Button>
												{/snippet}
											</DropdownMenu.Trigger>
											<DropdownMenu.Content align="end">
												<DropdownMenu.Item onSelect={() => renew(i)}>Make a new link</DropdownMenu.Item>
												<DropdownMenu.Item variant="destructive" onSelect={() => cancel(i)}>Cancel invite</DropdownMenu.Item>
											</DropdownMenu.Content>
										</DropdownMenu.Root>
									</div>
								</Table.Cell>
							</Table.Row>
						{/each}
					</Table.Body>
				</Table.Root>
			</div>
		</section>
	{/if}
</div>

<Dialog.Root bind:open={inviting}>
	<Dialog.Content class="min-w-0 sm:max-w-md [&>*]:min-w-0">
		{#if link}
			<Dialog.Header>
				<Dialog.Title>Send this link to {name}</Dialog.Title>
				<Dialog.Description>
					{renewed ? 'The old link no longer works. ' : ''}Send it however you like (WhatsApp, email). It works once and ends in 7 days. You can copy it again from Invites not used yet.
				</Dialog.Description>
			</Dialog.Header>
			<div class="bg-muted flex min-w-0 items-center gap-2 rounded-md border p-2 ps-3">
				<code class="min-w-0 flex-1 truncate font-mono text-xs">{link}</code>
				<Button size="sm" onclick={() => navigator.clipboard.writeText(link).then(() => toast.success('Link copied'))}><Copy /> Copy</Button>
			</div>
			<Dialog.Footer><Button variant="outline" onclick={() => (inviting = false)}>Done</Button></Dialog.Footer>
		{:else}
			<form class="grid gap-4" onsubmit={invite}>
				<Dialog.Header>
					<Dialog.Title>Invite someone</Dialog.Title>
					<Dialog.Description>Every folder is hidden for them until you open it in the project's Folder access.</Dialog.Description>
				</Dialog.Header>
				<div class="grid gap-2">
					<Label for="iname">Their name</Label>
					<Input id="iname" bind:value={name} required />
				</div>
				<div class="grid gap-2">
					<Label>Role</Label>
					<Select.Root type="single" bind:value={role}>
						<Select.Trigger class="w-full">{roles.find((r) => String(r.id) === role)?.name ?? 'Pick a role'}</Select.Trigger>
						<Select.Content>
							{#each roles as r (r.id)}<Select.Item value={String(r.id)} label={r.name}>{r.name}</Select.Item>{/each}
						</Select.Content>
					</Select.Root>
				</div>
				<fieldset class="grid gap-2">
					<legend class="mb-2 text-sm font-medium">Projects</legend>
					{#each projects as pr (pr.id)}
						<label class="flex items-center gap-2.5 text-sm">
							<Checkbox
								checked={chosen.includes(pr.id)}
								onCheckedChange={(v) => (chosen = v ? [...chosen, pr.id] : chosen.filter((x) => x !== pr.id))}
							/>
							{pr.name}
						</label>
					{:else}
						<p class="text-muted-foreground text-sm">No projects yet. You can add them to one later.</p>
					{/each}
				</fieldset>
				<Dialog.Footer>
					<Button type="button" variant="outline" onclick={() => (inviting = false)}>Cancel</Button>
					<Button type="submit" disabled={!name || !role || sending}>Create invite link</Button>
				</Dialog.Footer>
			</form>
		{/if}
	</Dialog.Content>
</Dialog.Root>

<Dialog.Root open={!!removing} onOpenChange={(o) => !o && (removing = null)}>
	<Dialog.Content>
		<Dialog.Header>
			<Dialog.Title>Remove {removing?.name}?</Dialog.Title>
			<Dialog.Description>They're logged out at once and lose access to every project here.</Dialog.Description>
		</Dialog.Header>
		<Dialog.Footer>
			<Button variant="outline" onclick={() => (removing = null)}>Cancel</Button>
			<Button variant="destructive" onclick={remove}>Remove</Button>
		</Dialog.Footer>
	</Dialog.Content>
</Dialog.Root>

<Dialog.Root open={resetting !== null} onOpenChange={(o) => !o && (resetting = null)}>
	<Dialog.Content>
		<Dialog.Header>
			<Dialog.Title>Reset two-step sign-in for {resetting?.name}?</Dialog.Title>
			<Dialog.Description>
				Only for a lost phone. They're logged out, then log in with just their password and should turn it on again.
				Check it's really them first.
			</Dialog.Description>
		</Dialog.Header>
		<Dialog.Footer>
			<Button variant="outline" onclick={() => (resetting = null)}>Cancel</Button>
			<Button variant="destructive" onclick={reset}>Reset</Button>
		</Dialog.Footer>
	</Dialog.Content>
</Dialog.Root>

<Dialog.Root open={ownKeys !== null} onOpenChange={(o) => !o && (ownKeys = null)}>
	<Dialog.Content class="sm:max-w-md">
		<Dialog.Header>
			<Dialog.Title>Let {ownKeys?.name} use their own AI keys in chat-only projects?</Dialog.Title>
			<Dialog.Description>
				Their chats would then send your code to their own AI account. Some providers keep every request where the
				account's holder can read it (OpenAI does by default), so they could see code that chat-only is meant to keep
				from them. Only for someone you'd trust with the code. Where they're a developer, their own keys already work.
			</Dialog.Description>
		</Dialog.Header>
		<Dialog.Footer>
			<Button variant="outline" onclick={() => (ownKeys = null)}>Cancel</Button>
			<Button onclick={() => ownKeys && setOwnKeys(ownKeys, true)}>Allow</Button>
		</Dialog.Footer>
	</Dialog.Content>
</Dialog.Root>

<Dialog.Root open={budgeting !== null} onOpenChange={(o) => !o && (budgeting = null)}>
	<Dialog.Content class="sm:max-w-md">
		<form class="grid gap-4" onsubmit={saveBudget}>
			<Dialog.Header>
				<Dialog.Title>{budgeting?.name}'s AI budget</Dialog.Title>
				<Dialog.Description>What they may spend on team keys each month. Their own keys don't count. When it's used up, their agents' AI calls are refused until the 1st.</Dialog.Description>
			</Dialog.Header>
			<Select.Root type="single" bind:value={budgetMode}>
				<Select.Trigger class="w-full">{budgetMode === 'default' ? 'The default for everyone' : budgetMode === 'none' ? 'No limit' : 'Their own amount'}</Select.Trigger>
				<Select.Content>
					<Select.Item value="default" label="The default for everyone">The default for everyone</Select.Item>
					<Select.Item value="own" label="Their own amount">Their own amount</Select.Item>
					<Select.Item value="none" label="No limit">No limit</Select.Item>
				</Select.Content>
			</Select.Root>
			{#if budgetMode === 'own'}
				<div class="relative">
					<span class="text-muted-foreground pointer-events-none absolute inset-y-0 start-3 flex items-center text-sm">$</span>
					<Input class="ps-6" type="number" min="0" step="1" inputmode="decimal" bind:value={budgetAmount} aria-label="Dollars a month" required />
				</div>
			{/if}
			<p class="text-muted-foreground text-xs">Set the default on <a href="/keys" class="text-link underline-offset-4 hover:underline">Keys & models</a>. See what everyone spent on <a href="/spend" class="text-link underline-offset-4 hover:underline">Spend</a>.</p>
			<Dialog.Footer>
				<Button variant="outline" type="button" onclick={() => (budgeting = null)}>Cancel</Button>
				<Button type="submit">Save</Button>
			</Dialog.Footer>
		</form>
	</Dialog.Content>
</Dialog.Root>
