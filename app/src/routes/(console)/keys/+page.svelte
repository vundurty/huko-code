<script lang="ts">
	// Keys & models. The owner manages the team's keys, their models and prices,
	// who may use each key, the default budget and model. Everyone sees the
	// models they can use, picks the one their agents start with, and (members)
	// can add their own keys.
	import KeyRound from '@lucide/svelte/icons/key-round';
	import Plus from '@lucide/svelte/icons/plus';
	import { toast } from 'svelte-sonner';
	import AddKeyDialog from '#lib/components/AddKeyDialog.svelte';
	import PageHeader from '#lib/components/PageHeader.svelte';
	import ProviderBlock from '#lib/components/ProviderBlock.svelte';
	import { agentsFor, api, type AiOverview } from '#lib/api.ts';
	import { Badge } from '#lib/components/ui/badge/index.ts';
	import { Button } from '#lib/components/ui/button/index.ts';
	import { Checkbox } from '#lib/components/ui/checkbox/index.ts';
	import { Input } from '#lib/components/ui/input/index.ts';
	import { Label } from '#lib/components/ui/label/index.ts';
	import * as Select from '#lib/components/ui/select/index.ts';
	import * as Table from '#lib/components/ui/table/index.ts';
	import { cents, money, tokens } from '#lib/format.ts';
	import { session } from '#lib/session.svelte.ts';

	let data = $state<AiOverview | null>(null);
	let error = $state('');
	const load = () =>
		api<AiOverview>('/ai')
			.then((d) => {
				data = d;
				budget = d.default_budget_cents == null || d.default_budget_cents < 0 ? '' : String(d.default_budget_cents / 100);
				noLimit = d.default_budget_cents != null && d.default_budget_cents < 0;
			})
			.catch((e) => (error = e.message));
	load();

	const owner = $derived(session.me?.owner ?? false);
	const keys = $derived(owner ? (data?.team ?? []) : (data?.mine ?? []));
	let adding = $state(false);

	// The model my agents start with.
	const SERVER = '__server__';
	async function setMine(v: string) {
		try {
			await api('/ai/me', { method: 'PUT', body: { model: v === SERVER ? null : v } });
			toast.success('Saved. It applies the next time your workspace starts.');
			load();
		} catch (err) {
			toast.error((err as Error).message);
		}
	}

	// Owner: the defaults.
	let budget = $state('');
	let noLimit = $state(false);
	async function saveBudget(e: SubmitEvent) {
		e.preventDefault();
		const c = noLimit ? -1 : Math.round(Number(budget) * 100);
		if (!noLimit && (!budget.trim() || !Number.isFinite(c) || c < 0)) return toast.error('Type a monthly amount in dollars.');
		try {
			await api('/ai/settings', { method: 'PUT', body: { default_budget_cents: c } });
			toast.success('Default budget saved');
			load();
		} catch (err) {
			toast.error((err as Error).message);
		}
	}
	async function setServerModel(v: string) {
		await api('/ai/settings', { method: 'PUT', body: { default_model: v === SERVER ? '' : v } }).catch((err) => toast.error(err.message));
		load();
	}
</script>

<svelte:head><title>Keys & models · huko {'{c}'}ode</title></svelte:head>

<PageHeader title="Keys & models" description={owner ? 'The AI keys your team’s agents use. Keys never reach a workspace.' : 'The AI models you can use, and your own keys'}>
	{#snippet actions()}
		{#if data}<Button onclick={() => (adding = true)}><Plus /> <span class="max-md:hidden">{owner ? 'Add a key' : 'Add your own key'}</span><span class="md:hidden">Add</span></Button>{/if}
	{/snippet}
</PageHeader>

<div class="grid gap-8 p-4 md:p-6">
	{#if error}
		<p class="text-destructive text-sm">{error}</p>
	{:else if data}
		{#if !owner}
			<section class="grid gap-1">
				<h2 class="text-base">This month</h2>
				<p class="text-sm">
					{#if data.budget_cents == null}
						You've used {money(data.spent)} of team keys. You have no limit.
					{:else}
						You've used <strong>{money(data.spent)}</strong> of your {cents(data.budget_cents)} budget on team keys.
					{/if}
					<a href="/spend" class="text-link underline-offset-4 hover:underline">See spend</a>
				</p>
			</section>
		{/if}

		<section class="grid gap-3">
			<div class="flex items-baseline justify-between gap-3">
				<h2 class="text-base">{owner ? 'Team keys' : 'Your own keys'}</h2>
				{#if !owner}<p class="text-muted-foreground text-xs max-md:hidden">Not used on projects where you're chat-only, unless the owner allows it.</p>{/if}
			</div>
			{#each keys as p (p.id)}
				<ProviderBlock {p} people={data.people} codex={data.codex} onchange={load} />
			{:else}
				<div class="flex flex-col items-center gap-3 rounded-lg border border-dashed px-6 py-12 text-center">
					<KeyRound class="text-muted-foreground size-8" />
					{#if owner}
						<h3 class="text-lg">No AI keys yet</h3>
						<p class="text-muted-foreground max-w-md text-sm">Add a key from DeepSeek, Anthropic, OpenAI or another provider, or a local model server. Workspaces' agents use it through Code, so the key itself never reaches a workspace.</p>
					{:else}
						<h3 class="text-lg">No keys of your own</h3>
						<p class="text-muted-foreground max-w-md text-sm">You can use the team's models below. Add your own key to use other models; only you can use it, and it doesn't count toward your budget.</p>
					{/if}
					<Button onclick={() => (adding = true)}><Plus /> {owner ? 'Add a key' : 'Add your own key'}</Button>
				</div>
			{/each}
		</section>

		<section class="grid gap-3">
			<h2 class="text-base">Models you can use</h2>
			{#if data.models.length}
				<div class="rounded-lg border max-md:-mx-4 max-md:rounded-none max-md:border-x-0">
					<Table.Root>
						<Table.Header class="max-md:hidden">
							<Table.Row>
								<Table.Head class="ps-4">Model</Table.Head>
								<Table.Head>Key</Table.Head>
								<Table.Head>Works with</Table.Head>
								<Table.Head class="text-end pe-4">Context</Table.Head>
							</Table.Row>
						</Table.Header>
						<Table.Body>
							{#each data.models as m (m.name)}
								<Table.Row>
									<Table.Cell class="ps-4 max-md:py-3">
										<span class="font-mono text-[13px]">{m.name}</span>
										{#if m.name === data.model}<Badge variant="secondary" class="ms-2">starts with</Badge>{/if}
										<span class="text-muted-foreground block text-xs md:hidden">{m.own ? 'Your key' : m.provider} · {agentsFor(m.formats, data.codex).join(', ')}</span>
									</Table.Cell>
									<Table.Cell class="text-sm max-md:hidden">{m.own ? 'Your key' : m.provider}</Table.Cell>
									<Table.Cell class="text-muted-foreground text-sm max-md:hidden">{agentsFor(m.formats, data.codex).join(', ')}</Table.Cell>
									<Table.Cell class="text-muted-foreground pe-4 text-end text-sm tabular-nums max-md:hidden">{tokens(m.context)}</Table.Cell>
								</Table.Row>
							{/each}
						</Table.Body>
					</Table.Root>
				</div>
				<div class="grid max-w-md gap-2">
					<Label>The model your agents start with</Label>
					<Select.Root type="single" value={data.my_model ?? SERVER} onValueChange={setMine}>
						<Select.Trigger class="w-full font-mono text-[13px]">{data.my_model ?? `Default (${data.model ?? 'none'})`}</Select.Trigger>
						<Select.Content>
							<Select.Item value={SERVER} label="Default">Default{data.server_model ? ` (${data.server_model})` : ''}</Select.Item>
							{#each data.models as m (m.name)}<Select.Item value={m.name} label={m.name} class="font-mono text-[13px]">{m.name}</Select.Item>{/each}
						</Select.Content>
					</Select.Root>
					<p class="text-muted-foreground text-xs">Applies the next time your workspace starts. You can still switch models inside each agent.</p>
				</div>
			{:else}
				<p class="text-muted-foreground text-sm">{owner ? 'Add a key and turn on some of its models.' : 'None yet. Ask the owner to add a key, or add your own.'}</p>
			{/if}
		</section>

		{#if owner}
			<section class="grid gap-4">
				<h2 class="text-base">For everyone</h2>
				<form class="grid max-w-md gap-2" onsubmit={saveBudget}>
					<Label for="budget">Monthly AI budget per person</Label>
					<div class="flex items-center gap-2">
						<div class="relative flex-1">
							<span class="text-muted-foreground pointer-events-none absolute inset-y-0 start-3 flex items-center text-sm">$</span>
							<Input id="budget" class="ps-6" type="number" min="0" step="1" inputmode="decimal" bind:value={budget} disabled={noLimit} />
						</div>
						<Button type="submit" variant="outline">Save</Button>
					</div>
					<label class="flex items-center gap-2 text-sm"><Checkbox bind:checked={noLimit} /> No limit</label>
					<p class="text-muted-foreground text-xs">Counts only team keys, from the 1st of each month (UTC). You have no limit. Change one person's budget from People.</p>
				</form>
				{#if data.models.length}
					<div class="grid max-w-md gap-2">
						<Label>The model agents start with, unless someone picks their own</Label>
						<Select.Root type="single" value={data.server_model ?? SERVER} onValueChange={setServerModel}>
							<Select.Trigger class="w-full font-mono text-[13px]">{data.server_model ?? 'Automatic (the first Claude Code can use)'}</Select.Trigger>
							<Select.Content>
								<Select.Item value={SERVER} label="Automatic">Automatic (the first Claude Code can use)</Select.Item>
								{#each data.models as m (m.name)}<Select.Item value={m.name} label={m.name} class="font-mono text-[13px]">{m.name}</Select.Item>{/each}
							</Select.Content>
						</Select.Root>
					</div>
				{/if}
			</section>
		{/if}
	{/if}
</div>

{#if data}
	<AddKeyDialog bind:open={adding} kinds={data.kinds} {owner} ondone={load} />
{/if}
