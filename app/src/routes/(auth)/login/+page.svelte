<script lang="ts">
	import { goto } from '$app/navigation';
	import { api } from '#lib/api.ts';
	import { Button } from '#lib/components/ui/button/index.ts';
	import * as Card from '#lib/components/ui/card/index.ts';
	import { Input } from '#lib/components/ui/input/index.ts';
	import { Label } from '#lib/components/ui/label/index.ts';
	import { refresh } from '#lib/session.svelte.ts';

	let username = $state('');
	let password = $state('');
	let error = $state('');
	let busy = $state(false);
	/** Set when the password was right and the account wants a sign-in code. */
	let ticket = $state('');
	let code = $state('');

	async function submit(e: SubmitEvent) {
		e.preventDefault();
		busy = true;
		error = '';
		try {
			if (ticket) {
				await api('/login/code', { body: { ticket, code } });
			} else {
				const r = await api<{ code_needed?: boolean; ticket?: string }>('/login', {
					body: { username, password },
				});
				if (r.code_needed && r.ticket) {
					ticket = r.ticket;
					password = '';
					return;
				}
			}
			await refresh();
			goto('/');
		} catch (err) {
			error = (err as Error).message;
			if (/log in again/i.test(error)) {
				ticket = '';
				code = '';
			}
		} finally {
			busy = false;
		}
	}
</script>

<svelte:head><title>Log in · huko {'{c}'}ode</title></svelte:head>

<Card.Root>
	<Card.Header>
		<Card.Title class="font-heading text-xl font-normal">{ticket ? 'Sign-in code' : 'Log in'}</Card.Title>
		{#if ticket}
			<Card.Description>The 6-digit code from your authenticator app, or a backup code.</Card.Description>
		{/if}
	</Card.Header>
	<Card.Content>
		<form class="grid gap-4" onsubmit={submit}>
			{#if ticket}
				<div class="grid gap-2">
					<Label for="code">Code</Label>
					<!-- svelte-ignore a11y_autofocus -->
					<Input
						id="code"
						bind:value={code}
						autocomplete="one-time-code"
						inputmode="text"
						class="font-mono tracking-widest"
						autofocus
						required
					/>
				</div>
				{#if error}<p class="text-destructive text-sm" role="alert">{error}</p>{/if}
				<Button type="submit" size="lg" disabled={busy || !code.trim()}>{busy ? 'Checking…' : 'Continue'}</Button>
				<Button type="button" variant="ghost" onclick={() => ((ticket = ''), (code = ''), (error = ''))}>Back</Button>
			{:else}
			<div class="grid gap-2">
				<Label for="username">Username</Label>
				<Input id="username" bind:value={username} autocomplete="username" required />
			</div>
			<div class="grid gap-2">
				<Label for="password">Password</Label>
				<Input id="password" type="password" bind:value={password} autocomplete="current-password" required />
			</div>
			{#if error}<p class="text-destructive text-sm" role="alert">{error}</p>{/if}
			<Button type="submit" size="lg" disabled={busy}>{busy ? 'Logging in…' : 'Log in'}</Button>
			{/if}
		</form>
	</Card.Content>
</Card.Root>
