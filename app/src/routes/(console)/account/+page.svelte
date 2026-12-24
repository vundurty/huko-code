<script lang="ts">
	import { toast } from 'svelte-sonner';
	import Copy from '@lucide/svelte/icons/copy';
	import Download from '@lucide/svelte/icons/download';
	import ShieldCheck from '@lucide/svelte/icons/shield-check';
	import PageHeader from '#lib/components/PageHeader.svelte';
	import { api, type Account } from '#lib/api.ts';
	import * as Alert from '#lib/components/ui/alert/index.ts';
	import { Badge } from '#lib/components/ui/badge/index.ts';
	import { Button } from '#lib/components/ui/button/index.ts';
	import * as Card from '#lib/components/ui/card/index.ts';
	import * as Dialog from '#lib/components/ui/dialog/index.ts';
	import { Input } from '#lib/components/ui/input/index.ts';
	import { Label } from '#lib/components/ui/label/index.ts';
	import { refresh } from '#lib/session.svelte.ts';

	let account = $state<Account | null>(null);
	const load = () => api<Account>('/account').then((a) => (account = a));
	load();

	// Change password.
	let current = $state('');
	let next = $state('');
	let pwError = $state('');
	let pwBusy = $state(false);
	async function changePassword(e: SubmitEvent) {
		e.preventDefault();
		pwBusy = true;
		pwError = '';
		try {
			await api('/account/password', { body: { current, new: next } });
			current = next = '';
			toast.success('Password changed. Other devices were logged out.');
		} catch (err) {
			pwError = (err as Error).message;
		} finally {
			pwBusy = false;
		}
	}

	// Two-step: one dialog walks through password → QR → code → backup codes.
	type Step = 'password' | 'scan' | 'codes';
	let open = $state(false);
	let step = $state<Step>('password');
	let action = $state<'on' | 'off' | 'codes'>('on');
	let password = $state('');
	let code = $state('');
	let qr = $state('');
	let secret = $state('');
	let codes = $state<string[]>([]);
	let error = $state('');
	let busy = $state(false);

	function begin(a: 'on' | 'off' | 'codes') {
		action = a;
		step = 'password';
		password = code = qr = secret = error = '';
		codes = [];
		open = true;
	}

	async function submit(e: SubmitEvent) {
		e.preventDefault();
		busy = true;
		error = '';
		try {
			if (step === 'password' && action === 'on') {
				const r = await api<{ secret: string; qr: string }>('/account/two-step/start', { body: { password } });
				qr = r.qr;
				secret = r.secret;
				step = 'scan';
			} else if (step === 'password' && action === 'codes') {
				codes = (await api<{ backup_codes: string[] }>('/account/backup-codes', { body: { password } })).backup_codes;
				step = 'codes';
			} else if (step === 'password' && action === 'off') {
				await api('/account/two-step/off', { body: { password } });
				open = false;
				toast.success('Two-step sign-in is off.');
			} else if (step === 'scan') {
				codes = (await api<{ backup_codes: string[] }>('/account/two-step/confirm', { body: { code } })).backup_codes;
				step = 'codes';
			}
			password = '';
			await Promise.all([load(), refresh()]);
		} catch (err) {
			error = (err as Error).message;
		} finally {
			busy = false;
		}
	}

	const codesText = $derived(
		`Backup codes for ${account?.username ?? ''} on ${location.host}\nEach works once, in place of the app's code.\n\n${codes.join('\n')}\n`,
	);
	function download() {
		const a = document.createElement('a');
		a.href = URL.createObjectURL(new Blob([codesText], { type: 'text/plain' }));
		a.download = `code-backup-codes-${account?.username ?? 'me'}.txt`;
		a.click();
		URL.revokeObjectURL(a.href);
	}
</script>

<svelte:head><title>Account · huko {'{c}'}ode</title></svelte:head>

<PageHeader title="Account" description={account ? `${account.name} · @${account.username}` : ''} />

<div class="grid max-w-3xl gap-4 p-4 md:p-6">
	{#if account}
		<Card.Root>
			<Card.Header>
				<Card.Title class="flex items-center gap-2">
					Two-step sign-in
					{#if account.two_step}<Badge class="bg-good/15 text-good border-transparent">On</Badge>
					{:else}<Badge variant="outline">Off</Badge>{/if}
				</Card.Title>
				<Card.Description>
					After your password, a 6-digit code from an authenticator app on your phone (Google Authenticator, 1Password,
					Authy and others).
				</Card.Description>
			</Card.Header>
			<Card.Content class="grid gap-3">
				{#if !account.two_step && account.owner}
					<Alert.Root>
						<ShieldCheck />
						<Alert.Title>Turn this on</Alert.Title>
						<Alert.Description>You hold the keys to every project here. A password alone is one leak away.</Alert.Description>
					</Alert.Root>
				{/if}
				<div class="flex flex-wrap items-center gap-2">
					{#if account.two_step}
						<span class="text-muted-foreground me-auto text-sm">{account.backup_left} of 10 backup codes left</span>
						<Button variant="outline" onclick={() => begin('codes')}>New backup codes</Button>
						<Button variant="outline" onclick={() => begin('off')}>Turn off</Button>
					{:else}
						<Button onclick={() => begin('on')}>Turn on</Button>
					{/if}
				</div>
			</Card.Content>
		</Card.Root>

		<Card.Root>
			<Card.Header>
				<Card.Title>Password</Card.Title>
				<Card.Description>Changing it logs you out everywhere else.</Card.Description>
			</Card.Header>
			<Card.Content>
				<form class="grid max-w-sm gap-4" onsubmit={changePassword}>
					<input type="text" autocomplete="username" value={account.username} hidden readonly />
					<div class="grid gap-2">
						<Label for="current">Current password</Label>
						<Input id="current" type="password" autocomplete="current-password" bind:value={current} required />
					</div>
					<div class="grid gap-2">
						<Label for="next">New password</Label>
						<Input id="next" type="password" autocomplete="new-password" minlength={12} bind:value={next} required />
						<p class="text-muted-foreground text-xs">12 characters or more.</p>
					</div>
					{#if pwError}<p class="text-destructive text-sm" role="alert">{pwError}</p>{/if}
					<div><Button type="submit" disabled={pwBusy || !current || next.length < 12}>Change password</Button></div>
				</form>
			</Card.Content>
		</Card.Root>
	{/if}
</div>

<Dialog.Root bind:open>
	<Dialog.Content class="[&>*]:min-w-0">
		<Dialog.Header>
			<Dialog.Title>
				{#if step === 'codes'}Your backup codes
				{:else if step === 'scan'}Scan with your app
				{:else if action === 'on'}Turn on two-step sign-in
				{:else if action === 'off'}Turn off two-step sign-in
				{:else}New backup codes{/if}
			</Dialog.Title>
			<Dialog.Description>
				{#if step === 'codes'}Each one works once if you lose your phone. Keep them somewhere safe: they won't be shown again.
				{:else if step === 'scan'}Then type the 6-digit code it shows.
				{:else if action === 'codes'}Your old backup codes stop working.
				{:else}Your password first.{/if}
			</Dialog.Description>
		</Dialog.Header>

		{#if step === 'codes'}
			<div class="bg-muted grid grid-cols-2 gap-x-6 gap-y-1.5 rounded-md border p-4 font-mono text-sm">
				{#each codes as c (c)}<span>{c}</span>{/each}
			</div>
			<Dialog.Footer>
				<Button variant="outline" onclick={() => navigator.clipboard.writeText(codesText).then(() => toast.success('Codes copied'))}><Copy /> Copy</Button>
				<Button variant="outline" onclick={download}><Download /> Download</Button>
				<Button onclick={() => (open = false)}>I saved them</Button>
			</Dialog.Footer>
		{:else}
			<form class="grid gap-4" onsubmit={submit}>
				{#if step === 'scan'}
					<div class="flex justify-center">
						<div class="size-52 rounded-md bg-white p-2 [&>svg]:size-full">{@html qr}</div>
					</div>
					<div class="grid gap-1.5">
						<span class="text-muted-foreground text-xs font-medium">Can't scan? Type this key into the app</span>
						<code class="bg-muted rounded-md border p-2 text-center font-mono text-xs break-all">{secret.match(/.{1,4}/g)?.join(' ')}</code>
					</div>
					<div class="grid gap-2">
						<Label for="tcode">Code from the authenticator app</Label>
						<Input id="tcode" bind:value={code} autocomplete="one-time-code" inputmode="numeric" class="font-mono tracking-widest" required />
					</div>
				{:else}
					<input type="text" autocomplete="username" value={account?.username} hidden readonly />
					<div class="grid gap-2">
						<Label for="pw">Password</Label>
						<Input id="pw" type="password" autocomplete="current-password" bind:value={password} required />
					</div>
				{/if}
				{#if error}<p class="text-destructive text-sm" role="alert">{error}</p>{/if}
				<Dialog.Footer>
					<Button type="button" variant="outline" onclick={() => (open = false)}>Cancel</Button>
					<Button type="submit" variant={action === 'off' ? 'destructive' : 'default'} disabled={busy}>
						{step === 'scan' ? 'Turn on' : action === 'off' ? 'Turn off' : 'Continue'}
					</Button>
				</Dialog.Footer>
			</form>
		{/if}
	</Dialog.Content>
</Dialog.Root>
