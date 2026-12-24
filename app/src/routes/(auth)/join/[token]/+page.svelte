<script lang="ts">
	import { goto } from '$app/navigation';
	import { page } from '$app/state';
	import { api } from '#lib/api.ts';
	import { Button } from '#lib/components/ui/button/index.ts';
	import * as Card from '#lib/components/ui/card/index.ts';
	import { Input } from '#lib/components/ui/input/index.ts';
	import { Label } from '#lib/components/ui/label/index.ts';
	import { refresh } from '#lib/session.svelte.ts';

	const token = $derived(page.params.token ?? '');
	let invite = $state<{ name: string; role: string } | null>(null);
	let problem = $state('');
	let name = $state('');
	let username = $state('');
	let password = $state('');
	let error = $state('');
	let busy = $state(false);

	$effect(() => {
		api<{ name: string; role: string }>(`/invite/${encodeURIComponent(token)}`)
			.then((i) => {
				invite = i;
				name = i.name;
			})
			.catch((e) => (problem = e.message));
	});

	async function submit(e: SubmitEvent) {
		e.preventDefault();
		busy = true;
		error = '';
		try {
			await api('/join', { body: { token, name, username, password } });
			await refresh();
			goto('/');
		} catch (err) {
			error = (err as Error).message;
		} finally {
			busy = false;
		}
	}
</script>

<svelte:head><title>Join · huko {'{c}'}ode</title></svelte:head>

<Card.Root>
	{#if problem}
		<Card.Header>
			<Card.Title class="font-heading text-xl font-normal">This link doesn't work</Card.Title>
			<Card.Description>{problem} Ask whoever invited you for a new one.</Card.Description>
		</Card.Header>
	{:else if invite}
		<Card.Header>
			<Card.Title class="font-heading text-xl font-normal">Join the team</Card.Title>
			<Card.Description>You're invited as <span class="text-foreground font-medium">{invite.role}</span>. Pick a username and password.</Card.Description>
		</Card.Header>
		<Card.Content>
			<form class="grid gap-4" onsubmit={submit}>
				<div class="grid gap-2">
					<Label for="name">Your name</Label>
					<Input id="name" bind:value={name} autocomplete="name" required />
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
				<Button type="submit" size="lg" disabled={busy}>{busy ? 'Joining…' : 'Join'}</Button>
			</form>
		</Card.Content>
	{/if}
</Card.Root>
