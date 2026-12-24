<script lang="ts">
	// Backups (owner only): the list, "Back up now", downloads, and the
	// recovery key that opens them (password and code asked again).
	import { toast } from 'svelte-sonner';
	import Download from '@lucide/svelte/icons/download';
	import KeyRound from '@lucide/svelte/icons/key-round';
	import TriangleAlert from '@lucide/svelte/icons/triangle-alert';
	import PageHeader from '#lib/components/PageHeader.svelte';
	import { api, type BackupsOverview } from '#lib/api.ts';
	import * as Alert from '#lib/components/ui/alert/index.ts';
	import { Badge } from '#lib/components/ui/badge/index.ts';
	import { Button } from '#lib/components/ui/button/index.ts';
	import * as Dialog from '#lib/components/ui/dialog/index.ts';
	import { Input } from '#lib/components/ui/input/index.ts';
	import { Label } from '#lib/components/ui/label/index.ts';
	import * as Table from '#lib/components/ui/table/index.ts';
	import { session } from '#lib/session.svelte.ts';

	let o = $state<BackupsOverview | null>(null);
	const load = () => api<BackupsOverview>('/backups').then((r) => (o = r));
	load();

	const KIND = { daily: 'Daily', asked: 'Asked for', update: 'Before an update' } as const;
	const when = (t: number) => new Date(t * 1000).toLocaleString(undefined, { dateStyle: 'medium', timeStyle: 'short' });
	const size = (b: number) =>
		b < 1024 * 1024 ? `${Math.max(1, Math.round(b / 1024))} KB` : `${(b / 1024 / 1024).toFixed(b < 10 * 1024 * 1024 ? 1 : 0)} MB`;

	let making = $state(false);
	async function now() {
		making = true;
		try {
			await api('/backups', { method: 'POST' });
			toast.success('Backed up');
			await load();
		} catch (e) {
			toast.error((e as Error).message);
		} finally {
			making = false;
		}
	}

	// The recovery key.
	let open = $state(false);
	let password = $state('');
	let code = $state('');
	let error = $state('');
	let busy = $state(false);
	function ask() {
		password = code = error = '';
		open = true;
	}
	async function getKey(e: SubmitEvent) {
		e.preventDefault();
		busy = true;
		error = '';
		try {
			const res = await fetch('/api/backups/recovery-key', {
				method: 'POST',
				headers: { 'content-type': 'application/json' },
				body: JSON.stringify({ password, code }),
			});
			if (!res.ok) {
				const d = await res.json().catch(() => ({}));
				throw new Error(d.error ?? `Something went wrong (${res.status}).`);
			}
			const a = document.createElement('a');
			a.href = URL.createObjectURL(await res.blob());
			a.download = 'huko-code-recovery-key.txt';
			a.click();
			URL.revokeObjectURL(a.href);
			open = false;
			toast.success('Recovery key downloaded');
			await load();
		} catch (e) {
			error = (e as Error).message;
		} finally {
			password = code = '';
			busy = false;
		}
	}
</script>

<svelte:head><title>Backups · huko {'{c}'}ode</title></svelte:head>

<PageHeader title="Backups" description="One a day, kept on this server, encrypted">
	{#snippet actions()}
		<Button variant="outline" onclick={ask} aria-label="Recovery key"><KeyRound /> <span class="max-md:hidden">Recovery key</span></Button>
		<Button onclick={now} disabled={making}>{making ? 'Backing up…' : 'Back up now'}</Button>
	{/snippet}
</PageHeader>

<div class="grid gap-4 md:p-6">
	{#if o && !o.recovery_key_at}
		<Alert.Root class="max-md:rounded-none max-md:border-x-0 max-md:border-t-0">
			<KeyRound />
			<Alert.Title>Download the recovery key</Alert.Title>
			<Alert.Description>
				Backups open only with it. Keep it away from this server, in a password manager. If the server is lost, the key and a
				backup bring everything back.
			</Alert.Description>
		</Alert.Root>
	{/if}
	{#if o?.error}
		<Alert.Root variant="destructive" class="max-md:rounded-none max-md:border-x-0 max-md:border-t-0">
			<TriangleAlert />
			<Alert.Title>The last backup failed</Alert.Title>
			<Alert.Description class="break-all">{o.error}</Alert.Description>
		</Alert.Root>
	{/if}

	{#if o}
		<div class="md:rounded-lg md:border">
			<Table.Root>
				<Table.Header class="max-md:hidden">
					<Table.Row>
						<Table.Head>Made</Table.Head>
						<Table.Head class="w-32">Kind</Table.Head>
						<Table.Head class="w-28">Size</Table.Head>
						<Table.Head class="w-16"></Table.Head>
					</Table.Row>
				</Table.Header>
				<Table.Body>
					{#each o.backups as b (b.name)}
						<Table.Row>
							<Table.Cell class="max-md:px-4 max-md:py-3">
								{when(b.at)}
								<span class="text-muted-foreground block text-xs md:hidden">{KIND[b.kind]} · {size(b.size)}</span>
							</Table.Cell>
							<Table.Cell class="max-md:hidden">
								<Badge variant={b.kind === 'daily' ? 'outline' : 'secondary'}>{KIND[b.kind]}</Badge>
							</Table.Cell>
							<Table.Cell class="text-muted-foreground max-md:hidden">{size(b.size)}</Table.Cell>
							<Table.Cell class="text-end max-md:pe-2">
								<Button variant="ghost" size="icon" href={`/api/backups/${b.name}`} download={b.name} aria-label="Download {b.name}"><Download /></Button>
							</Table.Cell>
						</Table.Row>
					{:else}
						<Table.Row>
							<Table.Cell colspan={4} class="text-muted-foreground py-8 text-center">No backups yet</Table.Cell>
						</Table.Row>
					{/each}
				</Table.Body>
			</Table.Root>
		</div>
		<p class="text-muted-foreground text-xs max-md:hidden">
			The newest {o.keep_daily} daily, {o.keep_asked} asked-for and {o.keep_update} before-update backups are kept. Download some now and then: a copy on this server
			won't help if the server is lost. Work not yet sent from a workspace or chat isn't in backups.
			{#if o.recovery_key_at}Recovery key last downloaded {when(o.recovery_key_at)}.{/if}
		</p>
	{/if}
</div>

<Dialog.Root bind:open>
	<Dialog.Content class="[&>*]:min-w-0">
		<Dialog.Header>
			<Dialog.Title>Recovery key</Dialog.Title>
			<Dialog.Description>
				With it, any backup can be read. Keep it away from this server and never share it. Your password first{session.me?.two_step
					? ', and a code from your app'
					: ''}.
			</Dialog.Description>
		</Dialog.Header>
		<form class="grid gap-4" onsubmit={getKey}>
			<input type="text" autocomplete="username" value={session.me?.username} hidden readonly />
			<div class="grid gap-2">
				<Label for="pw">Password</Label>
				<Input id="pw" type="password" autocomplete="current-password" bind:value={password} required />
			</div>
			{#if session.me?.two_step}
				<div class="grid gap-2">
					<Label for="tcode">Code from the app</Label>
					<Input id="tcode" bind:value={code} autocomplete="one-time-code" inputmode="numeric" class="font-mono tracking-widest" required />
				</div>
			{/if}
			{#if error}<p class="text-destructive text-sm" role="alert">{error}</p>{/if}
			<Dialog.Footer>
				<Button type="button" variant="outline" onclick={() => (open = false)}>Cancel</Button>
				<Button type="submit" disabled={busy || !password}><Download /> Download</Button>
			</Dialog.Footer>
		</form>
	</Dialog.Content>
</Dialog.Root>
