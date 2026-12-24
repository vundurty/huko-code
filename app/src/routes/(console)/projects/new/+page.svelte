<script lang="ts">
	import { goto } from '$app/navigation';
	import Check from '@lucide/svelte/icons/check';
	import Copy from '@lucide/svelte/icons/copy';
	import ExternalLink from '@lucide/svelte/icons/external-link';
	import X from '@lucide/svelte/icons/x';
	import Loader from '@lucide/svelte/icons/loader-2';
	import { toast } from 'svelte-sonner';
	import PageHeader from '#lib/components/PageHeader.svelte';
	import { api, type Check as CheckResult } from '#lib/api.ts';
	import * as Alert from '#lib/components/ui/alert/index.ts';
	import { Button } from '#lib/components/ui/button/index.ts';
	import * as Card from '#lib/components/ui/card/index.ts';
	import { Input } from '#lib/components/ui/input/index.ts';
	import { Label } from '#lib/components/ui/label/index.ts';
	import { repoName } from '#lib/format.ts';

	let address = $state('');
	let name = $state('');
	let nameTouched = $state(false);
	let branch = $state('');
	let draft = $state('');
	let key = $state('');
	let checking = $state(false);
	let importing = $state(false);
	let result = $state<{ repo: string; check: CheckResult } | null>(null);
	let error = $state('');

	api<{ draft: string; public_key: string }>('/projects/key', { method: 'POST' })
		.then((r) => {
			draft = r.draft;
			key = r.public_key;
		})
		.catch((e) => (error = e.message));

	// "github.com/yourteam/shop-web" → "yourteam/shop-web", for links and the default name.
	const repo = $derived.by(() => {
		const m = address.trim().match(/^(?:https?:\/\/)?(?:www\.)?(?:github\.com[/:]|git@github\.com:)?([\w.-]+)\/([\w.-]+?)(?:\.git)?\/?$/);
		return m ? `${m[1]}/${m[2]}` : '';
	});
	$effect(() => {
		if (!nameTouched) name = repo ? repoName(repo) : '';
	});

	async function copyKey() {
		await navigator.clipboard.writeText(key);
		toast.success('Key copied');
	}

	async function check() {
		checking = true;
		error = '';
		try {
			result = await api('/projects/check', { body: { draft, repo: address } });
			if (result?.check.default_branch && !branch) branch = result.check.default_branch;
		} catch (e) {
			error = (e as Error).message;
		} finally {
			checking = false;
		}
	}

	async function importIt() {
		importing = true;
		error = '';
		try {
			const r = await api<{ id: number }>('/projects', { body: { draft, repo: address, name, branch: branch || 'main' } });
			toast.success(`${name} added`);
			goto(`/projects/${r.id}`);
		} catch (e) {
			error = (e as Error).message;
		} finally {
			importing = false;
		}
	}
</script>

<svelte:head><title>Add a project · huko {'{c}'}ode</title></svelte:head>

<PageHeader title="Add a project from GitHub" back={{ href: '/', label: 'Projects' }} />

<div class="grid gap-6 p-4 md:p-6 lg:grid-cols-[minmax(0,1fr)_320px]">
	<div class="grid min-w-0 content-start gap-4">
		<Card.Root>
			<Card.Header>
				<Card.Title>1. Repository</Card.Title>
				<Card.Description>A private repository works best.</Card.Description>
			</Card.Header>
			<Card.Content class="grid gap-4 sm:grid-cols-2">
				<div class="grid gap-2 sm:col-span-2">
					<Label for="repo">GitHub address</Label>
					<Input id="repo" bind:value={address} placeholder="github.com/yourteam/shop-web" class="font-mono" autocomplete="off" />
				</div>
				<div class="grid gap-2">
					<Label for="name">Project name</Label>
					<Input id="name" bind:value={name} oninput={() => (nameTouched = true)} />
				</div>
				<div class="grid gap-2">
					<Label for="branch">Main branch</Label>
					<Input id="branch" bind:value={branch} placeholder="Found when you check" class="font-mono" />
				</div>
			</Card.Content>
		</Card.Root>

		<Card.Root>
			<Card.Header>
				<Card.Title>2. Give this server access</Card.Title>
				<Card.Description>
					On GitHub, open the repository's <span class="text-foreground">Settings → Deploy keys → Add deploy key</span>, paste this key,
					and tick <span class="text-foreground">Allow write access</span> so merged work can be pushed back.
				</Card.Description>
			</Card.Header>
			<Card.Content class="grid min-w-0 gap-3">
				<div class="bg-muted flex min-w-0 items-center gap-2 rounded-md border p-2 ps-3">
					<code class="min-w-0 flex-1 truncate font-mono text-xs">{key || 'Making a key…'}</code>
					<Button variant="outline" size="sm" onclick={copyKey} disabled={!key}><Copy /> Copy</Button>
				</div>
				{#if repo}
					<Button variant="link" class="justify-self-start px-0" href="https://github.com/{repo}/settings/keys/new" target="_blank" rel="noreferrer">
						Open Deploy keys for {repo} <ExternalLink />
					</Button>
				{/if}
				<p class="text-muted-foreground text-xs">The key works for this one repository only. Its private half never leaves this server.</p>
			</Card.Content>
		</Card.Root>

		<Card.Root>
			<Card.Header>
				<Card.Title>3. Check and import</Card.Title>
			</Card.Header>
			<Card.Content class="grid gap-4">
				{#if result}
					<ul class="grid gap-1.5 text-sm">
						<li class="flex items-center gap-2">
							{#if result.check.read}<Check class="text-good size-4" />{:else}<X class="text-destructive size-4" />{/if}
							Can read github.com/{result.repo}
						</li>
						<li class="flex items-center gap-2">
							{#if result.check.write}<Check class="text-good size-4" />{:else}<X class="text-destructive size-4" />{/if}
							Can push merged work back
						</li>
					</ul>
					{#if result.check.empty}
						<Alert.Root><Alert.Description>
							This repository is empty. Importing it puts a short README on <span class="font-mono">{branch || 'main'}</span> as its first commit, so there's something to work on.
							{#if !result.check.write}It needs write access for that.{/if}
						</Alert.Description></Alert.Root>
					{/if}
					{#if result.check.problem}
						<Alert.Root variant="destructive"><Alert.Description>{result.check.problem}</Alert.Description></Alert.Root>
					{/if}
				{/if}
				{#if error}
					<Alert.Root variant="destructive"><Alert.Description>{error}</Alert.Description></Alert.Root>
				{/if}
				<div class="flex flex-wrap gap-2">
					<Button variant={result?.check.read ? 'outline' : 'default'} onclick={check} disabled={!repo || !draft || checking}>
						{#if checking}<Loader class="animate-spin" />{/if} Check access
					</Button>
					<Button onclick={importIt} disabled={!result?.check.read || (result.check.empty && !result.check.write) || !name || importing}>
						{#if importing}<Loader class="animate-spin" />{/if} Import project
					</Button>
				</div>
				{#if result?.check.read && !result.check.write}
					<p class="text-muted-foreground text-xs">You can import with read access now and turn on write access later.</p>
				{/if}
			</Card.Content>
		</Card.Root>
	</div>

	<aside class="grid content-start gap-3 text-sm">
		<h2 class="text-base">After import</h2>
		<ul class="text-muted-foreground grid list-disc gap-2 ps-5">
			<li>Only you can see it at first.</li>
			<li>Every folder starts <span class="text-foreground">Hidden</span> for new people. You open up what each person needs.</li>
			<li>New commits on GitHub are pulled in every 10 minutes, or when you press Sync.</li>
			<li>Invite freelancers here, not on GitHub: GitHub would show them every folder.</li>
		</ul>
	</aside>
</div>
