<script lang="ts">
	// One key on the Keys & models page: its models with their prices, and a
	// menu to test it, replace the key, choose who may use it, or remove it.
	import MoreHorizontal from '@lucide/svelte/icons/more-horizontal';
	import Plus from '@lucide/svelte/icons/plus';
	import TriangleAlert from '@lucide/svelte/icons/triangle-alert';
	import { toast } from 'svelte-sonner';
	import ModelPicker from '#lib/components/ModelPicker.svelte';
	import { agentsFor, api, type AiModel, type AiProvider } from '#lib/api.ts';
	import { Badge } from '#lib/components/ui/badge/index.ts';
	import { Button } from '#lib/components/ui/button/index.ts';
	import { Checkbox } from '#lib/components/ui/checkbox/index.ts';
	import * as Dialog from '#lib/components/ui/dialog/index.ts';
	import * as DropdownMenu from '#lib/components/ui/dropdown-menu/index.ts';
	import { Input } from '#lib/components/ui/input/index.ts';
	import { Label } from '#lib/components/ui/label/index.ts';
	import * as Select from '#lib/components/ui/select/index.ts';
	import * as Table from '#lib/components/ui/table/index.ts';
	import { ago, tokens } from '#lib/format.ts';

	let {
		p,
		people = [],
		codex = false,
		onchange,
	}: { p: AiProvider; people?: { id: number; name: string }[]; codex?: boolean; onchange: () => void } = $props();

	const team = $derived(!p.own);
	const who = $derived(p.everyone ? 'Everyone' : p.people.length === 1 ? '1 person' : `${p.people.length} people`);
	const price = (x: number | null) => (x == null ? '—' : `$${+x.toFixed(4)}`);
	const local = $derived(p.kind === 'local');

	// Test, and add models from the provider's list.
	let testing = $state(false);
	let available = $state<string[] | null>(null);
	let adding = $state(false);
	async function test(thenPick: boolean) {
		testing = true;
		try {
			const r = await api<{ available: string[] }>(`/ai/providers/${p.id}/test`, { method: 'POST' });
			if (thenPick) available = r.available;
			else toast.success(`${p.name} works (${r.available.length} models offered)`);
		} catch (err) {
			toast.error((err as Error).message);
		} finally {
			testing = false;
			onchange();
		}
	}
	async function pick(chosen: string[]) {
		adding = true;
		try {
			await api(`/ai/providers/${p.id}/models`, { body: { upstream: chosen } });
			available = null;
			onchange();
		} catch (err) {
			toast.error((err as Error).message);
		} finally {
			adding = false;
		}
	}

	// Prices and context of one model.
	let editing = $state<AiModel | null>(null);
	let form = $state({ price_in: '', price_out: '', price_cache_read: '', price_cache_write: '', context: '' });
	function edit(m: AiModel) {
		const s = (x: number | null) => (x == null ? '' : String(x));
		form = {
			price_in: s(m.price_in),
			price_out: s(m.price_out),
			price_cache_read: s(m.price_cache_read),
			price_cache_write: s(m.price_cache_write),
			context: s(m.context),
		};
		editing = m;
	}
	async function saveModel(e: SubmitEvent) {
		e.preventDefault();
		if (!editing) return;
		const n = (s: string) => (s.trim() === '' ? null : Number(s));
		try {
			await api(`/ai/models/${editing.id}`, {
				method: 'PUT',
				body: {
					price_in: n(form.price_in),
					price_out: n(form.price_out),
					price_cache_read: n(form.price_cache_read),
					price_cache_write: n(form.price_cache_write),
					context: n(form.context),
				},
			});
			editing = null;
			onchange();
		} catch (err) {
			toast.error((err as Error).message);
		}
	}
	async function turnOff(m: AiModel) {
		await api(`/ai/models/${m.id}`, { method: 'DELETE' }).catch((err) => toast.error(err.message));
		onchange();
	}

	// Replace the key.
	let replacing = $state(false);
	let newKey = $state('');
	let saving = $state(false);
	async function replace(e: SubmitEvent) {
		e.preventDefault();
		saving = true;
		try {
			await api(`/ai/providers/${p.id}`, { method: 'PUT', body: { key: newKey } });
			toast.success('Key replaced');
			replacing = false;
			onchange();
		} catch (err) {
			toast.error((err as Error).message);
		} finally {
			saving = false;
		}
	}

	// Who may use a team key.
	let choosing = $state(false);
	let everyone = $state('yes');
	let picked = $state<number[]>([]);
	function startWho() {
		everyone = p.everyone ? 'yes' : 'no';
		picked = [...p.people];
		choosing = true;
	}
	async function saveWho(e: SubmitEvent) {
		e.preventDefault();
		try {
			await api(`/ai/providers/${p.id}`, { method: 'PUT', body: { everyone: everyone === 'yes', people: picked } });
			choosing = false;
			onchange();
		} catch (err) {
			toast.error((err as Error).message);
		}
	}

	let removing = $state(false);
	async function remove() {
		await api(`/ai/providers/${p.id}`, { method: 'DELETE' }).catch((err) => toast.error(err.message));
		removing = false;
		toast.success(`${p.name} removed`);
		onchange();
	}
</script>

<section class="rounded-lg border max-md:-mx-4 max-md:rounded-none max-md:border-x-0">
	<header class="flex items-start gap-3 border-b px-4 py-3">
		<div class="min-w-0 flex-1">
			<div class="flex flex-wrap items-baseline gap-x-2 gap-y-0.5">
				<h3 class="text-base">{p.name}</h3>
				<span class="text-muted-foreground text-sm">{p.kind_label}{p.key_last4 ? ` · key ending ${p.key_last4}` : ''}{p.base_url ? ` · ${p.base_url}` : ''}</span>
			</div>
			<p class="text-muted-foreground mt-0.5 text-xs">
				Works with {agentsFor(p.formats, codex).join(', ') || 'no agent yet'}{p.slug ? ` · models are called ${p.slug}/…` : ''}{p.tested ? ` · tested ${ago(p.tested).toLowerCase()}` : ''}
			</p>
			{#if p.test_error}
				<p class="text-destructive mt-1 flex items-center gap-1.5 text-sm"><TriangleAlert class="size-4 shrink-0" /> {p.test_error}</p>
			{/if}
		</div>
		{#if team}<Badge variant="secondary" class="shrink-0">{who}</Badge>{/if}
		<DropdownMenu.Root>
			<DropdownMenu.Trigger>
				{#snippet child({ props })}
					<Button variant="ghost" size="icon-sm" aria-label="More for {p.name}" {...props}><MoreHorizontal /></Button>
				{/snippet}
			</DropdownMenu.Trigger>
			<DropdownMenu.Content align="end">
				<DropdownMenu.Item onSelect={() => test(false)} disabled={testing}>Test it now</DropdownMenu.Item>
				{#if p.key_last4}<DropdownMenu.Item onSelect={() => { newKey = ''; replacing = true; }}>Replace the key</DropdownMenu.Item>{/if}
				{#if team}<DropdownMenu.Item onSelect={startWho}>Who can use it</DropdownMenu.Item>{/if}
				<DropdownMenu.Separator />
				<DropdownMenu.Item variant="destructive" onSelect={() => (removing = true)}>Remove {p.name}</DropdownMenu.Item>
			</DropdownMenu.Content>
		</DropdownMenu.Root>
	</header>

	<Table.Root>
		{#if p.models.length}
			<Table.Header class="max-md:hidden">
				<Table.Row>
					<Table.Head class="ps-4">Model, as agents call it</Table.Head>
					<Table.Head class="text-end">Input</Table.Head>
					<Table.Head class="text-end">Output</Table.Head>
					<Table.Head class="text-end">Cache read</Table.Head>
					<Table.Head class="text-end">Context</Table.Head>
					<Table.Head class="w-12"><span class="sr-only">Actions</span></Table.Head>
				</Table.Row>
			</Table.Header>
		{/if}
		<Table.Body>
			{#each p.models as m (m.id)}
				<Table.Row>
					<Table.Cell class="ps-4 max-md:py-3">
						<span class="font-mono text-[13px]">{m.name}</span>
						<span class="text-muted-foreground block text-xs md:hidden">
							{m.price_in == null ? (local ? 'free' : 'no price yet') : `${price(m.price_in)} in · ${price(m.price_out)} out per 1M`} · {tokens(m.context)}
						</span>
						{#if m.price_in == null && !local}
							<span class="text-warn block text-xs max-md:hidden">No price: its calls count as $0. Set one.</span>
						{/if}
					</Table.Cell>
					<Table.Cell class="text-end text-sm tabular-nums max-md:hidden">{local && m.price_in == null ? 'free' : price(m.price_in)}</Table.Cell>
					<Table.Cell class="text-end text-sm tabular-nums max-md:hidden">{local && m.price_out == null ? '' : price(m.price_out)}</Table.Cell>
					<Table.Cell class="text-muted-foreground text-end text-sm tabular-nums max-md:hidden">{local && m.price_cache_read == null ? '' : price(m.price_cache_read)}</Table.Cell>
					<Table.Cell class="text-muted-foreground text-end text-sm tabular-nums max-md:hidden">{tokens(m.context)}</Table.Cell>
					<Table.Cell class="pe-4">
						<DropdownMenu.Root>
							<DropdownMenu.Trigger>
								{#snippet child({ props })}
									<Button variant="ghost" size="icon-sm" aria-label="More for {m.name}" {...props}><MoreHorizontal /></Button>
								{/snippet}
							</DropdownMenu.Trigger>
							<DropdownMenu.Content align="end">
								<DropdownMenu.Item onSelect={() => edit(m)}>Prices and context</DropdownMenu.Item>
								<DropdownMenu.Item variant="destructive" onSelect={() => turnOff(m)}>Turn off</DropdownMenu.Item>
							</DropdownMenu.Content>
						</DropdownMenu.Root>
					</Table.Cell>
				</Table.Row>
			{/each}
			<Table.Row class="hover:bg-transparent">
				<Table.Cell colspan={6} class="px-4 py-2">
					<div class="flex flex-wrap items-center gap-3">
						<Button variant="ghost" size="sm" class="-ms-2" onclick={() => test(true)} disabled={testing}>
							<Plus /> {testing ? 'Asking the provider…' : 'Add models'}
						</Button>
						{#if p.models.length}<span class="text-muted-foreground text-xs max-md:hidden">Prices are US dollars per million tokens.</span>{/if}
					</div>
				</Table.Cell>
			</Table.Row>
		</Table.Body>
	</Table.Root>
</section>

<Dialog.Root open={available !== null} onOpenChange={(o) => !o && (available = null)}>
	<Dialog.Content class="min-w-0 sm:max-w-lg [&>*]:min-w-0">
		<Dialog.Header>
			<Dialog.Title>Add {p.name} models</Dialog.Title>
			<Dialog.Description>Prices fill in by themselves where OpenRouter's public list knows the model. Check them.</Dialog.Description>
		</Dialog.Header>
		{#if available}
			<ModelPicker {available} already={p.models.map((m) => m.upstream)} busy={adding} onpick={pick} oncancel={() => (available = null)} />
		{/if}
	</Dialog.Content>
</Dialog.Root>

<Dialog.Root open={editing !== null} onOpenChange={(o) => !o && (editing = null)}>
	<Dialog.Content class="sm:max-w-md">
		<form class="grid gap-4" onsubmit={saveModel}>
			<Dialog.Header>
				<Dialog.Title class="font-mono text-base">{editing?.name}</Dialog.Title>
				<Dialog.Description>US dollars per million tokens, from the provider's price page. Leave one empty if it's unknown.</Dialog.Description>
			</Dialog.Header>
			<div class="grid grid-cols-2 gap-3">
				{#each [['price_in', 'Input'], ['price_out', 'Output'], ['price_cache_read', 'Cache read'], ['price_cache_write', 'Cache write']] as [f, label] (f)}
					<div class="grid gap-1.5">
						<Label for="m-{f}">{label}</Label>
						<Input id="m-{f}" type="number" step="any" min="0" inputmode="decimal" bind:value={form[f as keyof typeof form]} />
					</div>
				{/each}
				<div class="col-span-2 grid gap-1.5">
					<Label for="m-ctx">Context size (tokens)</Label>
					<Input id="m-ctx" type="number" min="1000" step="1000" bind:value={form.context} placeholder="128000" />
				</div>
			</div>
			<Dialog.Footer>
				<Button variant="outline" type="button" onclick={() => (editing = null)}>Cancel</Button>
				<Button type="submit">Save</Button>
			</Dialog.Footer>
		</form>
	</Dialog.Content>
</Dialog.Root>

<Dialog.Root bind:open={replacing}>
	<Dialog.Content class="sm:max-w-md">
		<form class="grid gap-4" onsubmit={replace}>
			<Dialog.Header>
				<Dialog.Title>Replace the {p.name} key</Dialog.Title>
				<Dialog.Description>It's tested before the old one is dropped. Models and prices stay.</Dialog.Description>
			</Dialog.Header>
			<Input type="password" bind:value={newKey} required autocomplete="off" spellcheck="false" aria-label="New key" />
			<Dialog.Footer>
				<Button variant="outline" type="button" onclick={() => (replacing = false)}>Cancel</Button>
				<Button type="submit" disabled={saving}>{saving ? 'Testing…' : 'Test and replace'}</Button>
			</Dialog.Footer>
		</form>
	</Dialog.Content>
</Dialog.Root>

<Dialog.Root bind:open={choosing}>
	<Dialog.Content class="sm:max-w-md">
		<form class="grid gap-4" onsubmit={saveWho}>
			<Dialog.Header>
				<Dialog.Title>Who can use {p.name}</Dialog.Title>
				<Dialog.Description>You always can. Their spend on it counts toward their monthly budget.</Dialog.Description>
			</Dialog.Header>
			<Select.Root type="single" bind:value={everyone}>
				<Select.Trigger class="w-full">{everyone === 'yes' ? 'Everyone on this server' : 'Only the people I pick'}</Select.Trigger>
				<Select.Content>
					<Select.Item value="yes" label="Everyone on this server">Everyone on this server</Select.Item>
					<Select.Item value="no" label="Only the people I pick">Only the people I pick</Select.Item>
				</Select.Content>
			</Select.Root>
			{#if everyone === 'no'}
				<div class="grid max-h-64 gap-2 overflow-y-auto">
					{#each people as person (person.id)}
						<label class="flex items-center gap-2.5 text-sm">
							<Checkbox checked={picked.includes(person.id)} onCheckedChange={(v) => (picked = v ? [...picked, person.id] : picked.filter((x) => x !== person.id))} />
							{person.name}
						</label>
					{:else}
						<p class="text-muted-foreground text-sm">Nobody else has joined yet.</p>
					{/each}
				</div>
			{/if}
			<Dialog.Footer>
				<Button variant="outline" type="button" onclick={() => (choosing = false)}>Cancel</Button>
				<Button type="submit">Save</Button>
			</Dialog.Footer>
		</form>
	</Dialog.Content>
</Dialog.Root>

<Dialog.Root bind:open={removing}>
	<Dialog.Content class="sm:max-w-md">
		<Dialog.Header>
			<Dialog.Title>Remove {p.name}?</Dialog.Title>
			<Dialog.Description>Its models stop working for everyone at their next AI call. The key is deleted from this server; delete it at the provider too if you won't use it again.</Dialog.Description>
		</Dialog.Header>
		<Dialog.Footer>
			<Button variant="outline" onclick={() => (removing = false)}>Cancel</Button>
			<Button variant="destructive" onclick={remove}>Remove</Button>
		</Dialog.Footer>
	</Dialog.Content>
</Dialog.Root>
