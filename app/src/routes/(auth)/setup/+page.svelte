<script lang="ts">
	import { goto } from '$app/navigation';
	import { api } from '#lib/api.ts';
	import { Button } from '#lib/components/ui/button/index.ts';
	import * as Card from '#lib/components/ui/card/index.ts';
	import { Input } from '#lib/components/ui/input/index.ts';
	import { Label } from '#lib/components/ui/label/index.ts';
	import { refresh } from '#lib/session.svelte.ts';

	let code = $state('');
	let name = $state('');
	let username = $state('');
	let password = $state('');
	let error = $state('');
	let busy = $state(false);

	async function submit(e: SubmitEvent) {
		e.preventDefault();
		busy = true;
		error = '';
		try {
			await api('/setup', { body: { code, name, username, password } });
			await refresh();
			goto('/');
		} catch (err) {
			error = (err as Error).message;
		} finally {
			busy = false;
		}
	}
</script>

<svelte:head><title>Set up · huko {'{c}'}ode</title></svelte:head>

<Card.Root>
	<Card.Header>
		<Card.Title class="font-heading text-xl font-normal">Set up this server</Card.Title>
		<Card.Description>You become the owner. The setup code was printed when Code was installed.</Card.Description>
	</Card.Header>
	<Card.Content>
		<form class="grid gap-4" onsubmit={submit}>
			<div class="grid gap-2">
				<Label for="code">Setup code</Label>
				<Input id="code" bind:value={code} placeholder="ABCD-2345" autocomplete="off" class="font-mono tracking-widest uppercase" required />
			</div>
			<div class="grid gap-2">
				<Label for="name">Your name</Label>
				<Input id="name" bind:value={name} placeholder="Shown to your team" autocomplete="name" required />
			</div>
			<div class="grid gap-2">
				<Label for="username">Username</Label>
				<Input id="username" bind:value={username} autocomplete="username" required />
			</div>
			<div class="grid gap-2">
				<Label for="password">Password</Label>
				<Input id="password" type="password" bind:value={password} autocomplete="new-password" minlength={12} required />
				<p class="text-muted-foreground text-xs">12 characters or more.</p>
			</div>
			{#if error}<p class="text-destructive text-sm" role="alert">{error}</p>{/if}
			<Button type="submit" size="lg" disabled={busy}>{busy ? 'Setting up…' : 'Create owner account'}</Button>
		</form>
	</Card.Content>
</Card.Root>
