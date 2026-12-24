<script lang="ts">
	// Adding a key: pick the provider, paste the key, and the server tests it
	// before saving (a wrong key is never kept). Then pick which of its models
	// to turn on.
	import { untrack } from 'svelte';
	import { toast } from 'svelte-sonner';
	import ModelPicker from '#lib/components/ModelPicker.svelte';
	import { api, type AiKind, type AiProvider } from '#lib/api.ts';
	import { Button } from '#lib/components/ui/button/index.ts';
	import * as Dialog from '#lib/components/ui/dialog/index.ts';
	import { Input } from '#lib/components/ui/input/index.ts';
	import { Label } from '#lib/components/ui/label/index.ts';
	import * as Select from '#lib/components/ui/select/index.ts';

	let {
		open = $bindable(false),
		kinds,
		owner,
		ondone,
	}: { open: boolean; kinds: AiKind[]; owner: boolean; ondone: () => void } = $props();

	const offered = $derived(kinds.filter((k) => owner || !k.owner_only));
	let kind = $state('deepseek');
	let name = $state('');
	let key = $state('');
	let url = $state('');
	let busy = $state(false);
	let added = $state<{ provider: AiProvider; available: string[] } | null>(null);
	const k = $derived(offered.find((x) => x.id === kind));

	// Start fresh each time it opens (only then: the page reloading its data
	// after a save must not throw away the model list).
	$effect(() => {
		if (open) {
			untrack(() => {
				kind = offered[0]?.id ?? 'deepseek';
				name = key = url = '';
				added = null;
			});
		}
	});

	const placeholder: Record<string, string> = {
		local: 'http://192.168.1.10:11434',
		'custom-openai': 'https://api.example.com/v1',
		'custom-anthropic': 'https://api.example.com/anthropic',
	};

	async function save(e: SubmitEvent) {
		e.preventDefault();
		busy = true;
		try {
			added = await api<{ provider: AiProvider; available: string[] }>('/ai/providers', {
				body: { kind, name, key, base_url: url },
			});
			toast.success(`${added.provider.name} works. Now pick its models.`);
			ondone();
		} catch (err) {
			toast.error((err as Error).message);
		} finally {
			busy = false;
		}
	}

	async function pick(chosen: string[]) {
		if (!added) return;
		busy = true;
		try {
			await api(`/ai/providers/${added.provider.id}/models`, { body: { upstream: chosen } });
			toast.success(chosen.length > 1 ? `${chosen.length} models are on` : `${chosen[0]} is on`);
			open = false;
			ondone();
		} catch (err) {
			toast.error((err as Error).message);
		} finally {
			busy = false;
		}
	}
</script>

<Dialog.Root bind:open>
	<Dialog.Content class="min-w-0 sm:max-w-lg [&>*]:min-w-0">
		{#if added}
			<Dialog.Header>
				<Dialog.Title>Turn on {added.provider.name} models</Dialog.Title>
				<Dialog.Description>Only the models you turn on can be used. You can add more later.</Dialog.Description>
			</Dialog.Header>
			<ModelPicker available={added.available} {busy} onpick={pick} oncancel={() => (open = false)} cancelLabel="Later" />
		{:else}
			<form class="grid gap-4" onsubmit={save}>
				<Dialog.Header>
					<Dialog.Title>{owner ? 'Add a key' : 'Add your own key'}</Dialog.Title>
					<Dialog.Description>
						{owner
							? 'Your team uses it through Code. It never reaches a workspace.'
							: 'Only you can use it, and its spend is yours, not counted in your budget.'}
					</Dialog.Description>
				</Dialog.Header>
				<div class="grid gap-2">
					<Label>Provider</Label>
					<Select.Root type="single" bind:value={kind}>
						<Select.Trigger class="w-full">{k?.label ?? 'Pick one'}</Select.Trigger>
						<Select.Content>
							{#each offered as o (o.id)}<Select.Item value={o.id} label={o.label}>{o.label}</Select.Item>{/each}
						</Select.Content>
					</Select.Root>
				</div>
				{#if k?.url}
					<div class="grid gap-2">
						<Label for="kurl">Address</Label>
						<Input id="kurl" bind:value={url} placeholder={placeholder[kind]} required autocomplete="off" />
					</div>
				{/if}
				<div class="grid gap-2">
					<Label for="kkey">Key{k?.key ? '' : ' (if it needs one)'}</Label>
					<Input id="kkey" type="password" bind:value={key} required={k?.key} autocomplete="off" spellcheck="false" />
				</div>
				<div class="grid gap-2">
					<Label for="kname">Name (optional)</Label>
					<Input id="kname" bind:value={name} placeholder={k?.label.split(' (')[0]} maxlength={60} />
				</div>
				<Dialog.Footer>
					<Button variant="outline" type="button" onclick={() => (open = false)}>Cancel</Button>
					<Button type="submit" disabled={busy}>{busy ? 'Testing…' : 'Test and save'}</Button>
				</Dialog.Footer>
			</form>
		{/if}
	</Dialog.Content>
</Dialog.Root>
