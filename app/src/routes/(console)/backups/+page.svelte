<script lang="ts">
	// Backups (owner only): the list, "Back up now", downloads, and the
	// recovery key that opens them (password and code asked again).
	import { toast } from 'svelte-sonner';
	import Clock from '@lucide/svelte/icons/clock';
	import Cloud from '@lucide/svelte/icons/cloud';
	import Download from '@lucide/svelte/icons/download';
	import KeyRound from '@lucide/svelte/icons/key-round';
	import TriangleAlert from '@lucide/svelte/icons/triangle-alert';
	import PageHeader from '#lib/components/PageHeader.svelte';
	import { api, type BackupsOverview, type Offsite } from '#lib/api.ts';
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

	// When the daily one is made: kept in UTC, shown in the owner's time too.
	let timeOpen = $state(false);
	let time = $state('');
	let timeError = $state('');
	let timeBusy = $state(false);
	const local = (utc: string) => {
		const [h, m] = utc.split(':').map(Number);
		const d = new Date();
		d.setUTCHours(h, m, 0, 0);
		return d.toLocaleTimeString(undefined, { timeStyle: 'short' });
	};
	function changeTime() {
		time = o?.time ?? '00:00';
		timeError = '';
		timeOpen = true;
	}
	async function saveTime(e: SubmitEvent) {
		e.preventDefault();
		timeBusy = true;
		timeError = '';
		try {
			await api('/backups/time', { method: 'PUT', body: { time } });
			timeOpen = false;
			toast.success('Backup time saved');
			await load();
		} catch (err) {
			timeError = (err as Error).message;
		} finally {
			timeBusy = false;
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

	// Copies off this server (offsite.rs): S3-compatible storage the owner picks.
	let offOpen = $state(false);
	let off = $state({ endpoint: '', bucket: '', region: '', prefix: 'huko-code/', access_key: '', secret: '', password: '', code: '' });
	let offError = $state('');
	let offBusy = $state(false);
	let stopping = $state(false);
	const host = (u: string) => u.replace(/^https?:\/\//, '');
	function setUp(cur: Offsite | null) {
		off = {
			endpoint: cur?.endpoint ?? '',
			bucket: cur?.bucket ?? '',
			region: cur?.region && cur.region !== 'auto' ? cur.region : '',
			prefix: cur?.prefix ?? 'huko-code/',
			access_key: cur?.access_key ?? '',
			secret: '',
			password: '',
			code: '',
		};
		offError = '';
		offOpen = true;
	}
	async function saveOff(e: SubmitEvent) {
		e.preventDefault();
		offBusy = true;
		offError = '';
		try {
			await api('/backups/offsite', { method: 'PUT', body: off });
			offOpen = false;
			toast.success('Backups will be copied there');
			await load();
		} catch (err) {
			offError = (err as Error).message;
		} finally {
			off.password = off.code = off.secret = '';
			offBusy = false;
		}
	}
	async function stopOff() {
		try {
			await api('/backups/offsite', { method: 'DELETE' });
			stopping = false;
			toast.success('Copies stopped. What was copied stays there.');
			await load();
		} catch (err) {
			toast.error((err as Error).message);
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

	{#if o?.offsite?.error}
		<Alert.Root variant="destructive" class="max-md:rounded-none max-md:border-x-0 max-md:border-t-0">
			<Cloud />
			<Alert.Title>Copying off the server failed</Alert.Title>
			<Alert.Description class="break-all">{o.offsite.error} It tries again within the hour.</Alert.Description>
		</Alert.Root>
	{/if}

	{#if o}
		<div class="flex items-center gap-3 max-md:border-b max-md:px-4 max-md:py-3 md:rounded-lg md:border md:p-4">
			<Clock class="text-muted-foreground size-5 shrink-0" />
			<div class="min-w-0 flex-1">
				<p class="text-sm font-medium">Daily backup</p>
				<p class="text-muted-foreground truncate text-xs">{o.time} UTC · {local(o.time)} your time</p>
			</div>
			<Button variant="outline" size="sm" onclick={changeTime} aria-label="Change the daily backup time">Change</Button>
		</div>
		<div class="flex items-center gap-3 max-md:border-b max-md:px-4 max-md:py-3 md:rounded-lg md:border md:p-4">
			<Cloud class="text-muted-foreground size-5 shrink-0" />
			<div class="min-w-0 flex-1">
				<p class="text-sm font-medium">Copies off this server</p>
				<p class="text-muted-foreground truncate text-xs">
					{#if o.offsite}
						{o.offsite.bucket} at {host(o.offsite.endpoint)} · {o.offsite.copies} copied{o.offsite.last ? ` · last ${when(o.offsite.last.at)}` : ''}
					{:else}
						Off<span class="max-md:hidden">: send each backup to storage you choose too (Backblaze B2, Cloudflare R2, Hetzner, AWS…)</span>
					{/if}
				</p>
			</div>
			{#if o.offsite}
				<Button variant="ghost" size="sm" onclick={() => (stopping = true)}>Stop</Button>
				<Button variant="outline" size="sm" onclick={() => setUp(o?.offsite ?? null)}>Change</Button>
			{:else}
				<Button variant="outline" size="sm" onclick={() => setUp(null)}>Set up</Button>
			{/if}
		</div>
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
			The newest {o.keep_daily} daily, {o.keep_asked} asked-for and {o.keep_update} before-update backups are kept.{o.offsite
				? ' The copies off the server follow the same rule.'
				: ' Set up copies off the server, or download some now and then: a copy on this server won’t help if the server is lost.'} Work not yet sent from a workspace or chat isn't in backups.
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
					? ', and a code from your authenticator app'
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
					<Label for="tcode">Code from the authenticator app</Label>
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

<Dialog.Root bind:open={timeOpen}>
	<Dialog.Content>
		<Dialog.Header>
			<Dialog.Title>Daily backup time</Dialog.Title>
			<Dialog.Description>{time ? `${local(time)} your time` : 'Pick a time'}</Dialog.Description>
		</Dialog.Header>
		<form class="grid gap-4" onsubmit={saveTime}>
			<div class="grid gap-2">
				<Label for="btime">Time (UTC)</Label>
				<Input id="btime" type="time" bind:value={time} required />
			</div>
			{#if timeError}<p class="text-destructive text-sm" role="alert">{timeError}</p>{/if}
			<Dialog.Footer>
				<Button type="button" variant="outline" onclick={() => (timeOpen = false)}>Cancel</Button>
				<Button type="submit" disabled={timeBusy || !time}>Save</Button>
			</Dialog.Footer>
		</form>
	</Dialog.Content>
</Dialog.Root>

<Dialog.Root bind:open={offOpen}>
	<Dialog.Content class="max-h-[90dvh] overflow-y-auto [&>*]:min-w-0">
		<Dialog.Header>
			<Dialog.Title>Copies off this server</Dialog.Title>
			<Dialog.Description>
				Any S3-compatible storage. Backups are encrypted before they leave, so the storage can't read them. If it allows, use a key that can
				add files but not delete them: then someone who takes over this server can't wipe the copies.
			</Dialog.Description>
		</Dialog.Header>
		<form class="grid gap-4" onsubmit={saveOff}>
			<div class="grid gap-2">
				<Label for="ep">Storage address</Label>
				<Input id="ep" bind:value={off.endpoint} placeholder="https://s3.eu-central-003.backblazeb2.com" inputmode="url" autocomplete="off" required />
			</div>
			<div class="grid grid-cols-2 gap-3">
				<div class="grid gap-2">
					<Label for="bk">Bucket</Label>
					<Input id="bk" bind:value={off.bucket} autocomplete="off" required />
				</div>
				<div class="grid gap-2">
					<Label for="rg">Region</Label>
					<Input id="rg" bind:value={off.region} placeholder="auto" autocomplete="off" />
				</div>
			</div>
			<div class="grid gap-2">
				<Label for="px">Folder in the bucket</Label>
				<Input id="px" bind:value={off.prefix} autocomplete="off" />
			</div>
			<div class="grid gap-2">
				<Label for="ak">Access key ID</Label>
				<Input id="ak" bind:value={off.access_key} autocomplete="off" class="font-mono" required />
			</div>
			<div class="grid gap-2">
				<Label for="sk">Secret access key</Label>
				<Input id="sk" type="password" bind:value={off.secret} autocomplete="new-password" class="font-mono" required />
			</div>
			<input type="text" autocomplete="username" value={session.me?.username} hidden readonly />
			<div class="grid gap-2">
				<Label for="opw">Your password</Label>
				<Input id="opw" type="password" autocomplete="current-password" bind:value={off.password} required />
			</div>
			{#if session.me?.two_step}
				<div class="grid gap-2">
					<Label for="ocode">Code from the authenticator app</Label>
					<Input id="ocode" bind:value={off.code} autocomplete="one-time-code" inputmode="numeric" class="font-mono tracking-widest" required />
				</div>
			{/if}
			{#if offError}<p class="text-destructive text-sm break-words" role="alert">{offError}</p>{/if}
			<Dialog.Footer>
				<Button type="button" variant="outline" onclick={() => (offOpen = false)}>Cancel</Button>
				<Button type="submit" disabled={offBusy}>{offBusy ? 'Testing…' : 'Test and save'}</Button>
			</Dialog.Footer>
		</form>
	</Dialog.Content>
</Dialog.Root>

<Dialog.Root bind:open={stopping}>
	<Dialog.Content>
		<Dialog.Header>
			<Dialog.Title>Stop copying backups off the server?</Dialog.Title>
			<Dialog.Description>New backups stay on this server only. What was copied stays in the storage until you delete it there.</Dialog.Description>
		</Dialog.Header>
		<Dialog.Footer>
			<Button variant="outline" onclick={() => (stopping = false)}>Cancel</Button>
			<Button variant="destructive" onclick={stopOff}>Stop</Button>
		</Dialog.Footer>
	</Dialog.Content>
</Dialog.Root>
