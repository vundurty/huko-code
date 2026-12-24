<script lang="ts">
	// VS Code for one project, inside the console: a thin {c}ode bar on top
	// and the person's own workspace filling the rest of the window. The page
	// itself never scrolls. "@" puts it under the root layout only, so the
	// sidebar and the phone tab bar give VS Code their room.
	//
	// The workspace lives on its own site (ws.<domain>). The frame loads the
	// one-time link, which signs this browser in there; that site lets only
	// this console show it in a frame.
	import { goto } from '$app/navigation';
	import { page } from '$app/state';
	import ChevronLeft from '@lucide/svelte/icons/chevron-left';
	import ExternalLink from '@lucide/svelte/icons/external-link';
	import LoaderCircle from '@lucide/svelte/icons/loader-circle';
	import Play from '@lucide/svelte/icons/play';
	import Power from '@lucide/svelte/icons/power';
	import Send from '@lucide/svelte/icons/send';
	import { toast } from 'svelte-sonner';
	import Logo from '#lib/components/Logo.svelte';
	import { Button } from '#lib/components/ui/button/index.ts';
	import * as Dialog from '#lib/components/ui/dialog/index.ts';
	import { Input } from '#lib/components/ui/input/index.ts';
	import { Label } from '#lib/components/ui/label/index.ts';
	import { Textarea } from '#lib/components/ui/textarea/index.ts';
	import * as Tooltip from '#lib/components/ui/tooltip/index.ts';
	import { api, type Project } from '#lib/api.ts';
	import { startWorkspace } from '#lib/workspace.ts';

	const id = $derived(Number(page.params.id));
	const from = $derived(page.url.searchParams.get('from'));
	const back = $derived(
		from === 'workspaces'
			? { href: '/workspaces', label: 'Workspaces' }
			: from === 'project'
				? { href: `/projects/${id}`, label: 'Project' }
				: { href: '/', label: 'Projects' },
	);

	let name = $state('');
	let branch = $state('main');
	let hasPreview = $state(false);
	let error = $state('');
	let ws = $state<{ id: number; url: string } | null>(null);
	let loaded = $state(false);
	let frame = $state<HTMLIFrameElement | null>(null);
	let attempt = $state(0);
	let stopping = $state(false);

	const origin = $derived(ws ? new URL(ws.url).origin : '');

	$effect(() => {
		const pid = id;
		void attempt;
		let gone = false;
		error = '';
		ws = null;
		loaded = false;
		api<{ projects: Project[] }>('/projects')
			.then((r) => {
				const p = r.projects.find((p) => p.id === pid);
				if (!gone && p) {
					name = p.name;
					branch = p.branch;
					hasPreview = p.has_preview;
				}
			})
			.catch(() => {});
		startWorkspace(pid, () => gone)
			.then((w) => {
				if (gone) return;
				ws = w;
				api<{ review: OpenReview | null }>(`/workspaces/${w.id}/review`)
					.then((r) => !gone && (review = r.review))
					.catch(() => {});
			})
			.catch((e) => {
				if (!gone) error = (e as Error).message;
			});
		return () => (gone = true);
	});

	function onload() {
		loaded = true;
		frame?.focus();
	}

	// Send for review: the work in the workspace, saved or not, becomes a
	// review (or updates the open one this workspace sent).
	type OpenReview = { id: number; title: string; body: string };
	let review = $state<OpenReview | null>(null);
	let sendOpen = $state(false);
	let title = $state('');
	let notes = $state('');
	let sending = $state(false);
	function openSend() {
		title = review?.title ?? '';
		notes = review?.body ?? '';
		sendOpen = true;
	}
	async function send(e: SubmitEvent) {
		e.preventDefault();
		if (!ws) return;
		sending = true;
		try {
			const r = await api<{ id: number; updated: boolean }>(`/workspaces/${ws.id}/send`, {
				body: { title, body: notes },
			});
			review = { id: r.id, title: title.trim(), body: notes.trim() };
			sendOpen = false;
			toast.success(r.updated ? `Review #${r.id} updated` : `Sent for review as #${r.id}`, {
				action: { label: 'Open', onClick: () => window.open(`/reviews/${r.id}`, '_blank', 'noopener') },
			});
		} catch (err) {
			toast.error((err as Error).message);
		} finally {
			sending = false;
		}
	}

	async function stop() {
		if (!ws) return;
		stopping = true;
		try {
			await api(`/workspaces/${ws.id}/stop`, { method: 'POST' });
			toast.success(`Stopped your ${name || 'project'} workspace. Your files are kept.`);
			goto(back.href);
		} catch (e) {
			toast.error((e as Error).message);
			stopping = false;
		}
	}
</script>

<svelte:head><title>{name || 'VS Code'} · huko {'{c}'}ode</title></svelte:head>

<Tooltip.Provider>
<div class="bg-background fixed inset-0 flex flex-col">
	<header class="flex h-11 shrink-0 items-center gap-2 border-b px-2 md:px-3">
		<a href={back.href} class="text-muted-foreground hover:text-foreground flex h-8 items-center gap-0.5 rounded-md pe-2 text-sm" aria-label="Back to {back.label}">
			<ChevronLeft class="size-5" /><span class="max-md:hidden">{back.label}</span>
		</a>
		<div class="bg-border h-5 w-px max-md:hidden"></div>
		<Logo size={20} />
		<h1 class="min-w-0 truncate text-base">{name}</h1>
		{#if ws && !loaded}<LoaderCircle class="text-muted-foreground size-4 shrink-0 animate-spin" />{/if}
		<div class="flex-1"></div>
		{#if ws}
			{#if hasPreview}
				<Tooltip.Root>
					<Tooltip.Trigger>
						{#snippet child({ props })}
							<Button {...props} variant="outline" size="sm" href="/previews/w{ws?.id}?start=1" target="huko-preview-w{ws?.id}">
								<Play /><span class="max-md:hidden">Preview</span>
							</Button>
						{/snippet}
					</Tooltip.Trigger>
					<Tooltip.Content>Run your work, saved or not, in a new tab</Tooltip.Content>
				</Tooltip.Root>
			{/if}
			<Tooltip.Root>
				<Tooltip.Trigger>
					{#snippet child({ props })}
						<Button {...props} size="sm" onclick={openSend} disabled={!loaded}>
							<Send /><span class="max-md:hidden">{review ? `Update #${review.id}` : 'Send for review'}</span>
						</Button>
					{/snippet}
				</Tooltip.Trigger>
				<Tooltip.Content>{review ? `Send your latest work to review #${review.id}` : `Ask for your work to be merged into ${branch}`}</Tooltip.Content>
			</Tooltip.Root>
			<Tooltip.Root>
				<Tooltip.Trigger>
					{#snippet child({ props })}
						<Button {...props} variant="ghost" size="sm" href="{origin}/w/{ws?.id}/" target="_blank" rel="noopener">
							<ExternalLink /><span class="max-md:hidden">New tab</span>
						</Button>
					{/snippet}
				</Tooltip.Trigger>
				<Tooltip.Content>Open this workspace in its own tab</Tooltip.Content>
			</Tooltip.Root>
			<Tooltip.Root>
				<Tooltip.Trigger>
					{#snippet child({ props })}
						<Button {...props} variant="ghost" size="sm" onclick={stop} disabled={stopping}>
							<Power /><span class="max-md:hidden">{stopping ? 'Stopping…' : 'Stop'}</span>
						</Button>
					{/snippet}
				</Tooltip.Trigger>
				<Tooltip.Content>Stop the workspace now. Your files are kept.</Tooltip.Content>
			</Tooltip.Root>
		{/if}
	</header>

	<main class="relative min-h-0 flex-1">
		{#if ws}
			<iframe
				bind:this={frame}
				src={ws.url}
				title="VS Code: {name}"
				class="absolute inset-0 size-full border-0"
				allow="clipboard-read {origin}; clipboard-write {origin}; fullscreen {origin}"
				{onload}
			></iframe>
		{/if}
		{#if error}
			<div class="absolute inset-0 grid place-items-center p-6">
				<div class="flex max-w-sm flex-col items-center gap-4 text-center">
					<p class="text-destructive text-sm">{error}</p>
					<div class="flex gap-2">
						<Button onclick={() => attempt++}>Try again</Button>
						<Button variant="outline" href={back.href}>Back to {back.label}</Button>
					</div>
				</div>
			</div>
		{:else if !loaded}
			<div class="bg-background absolute inset-0 grid place-items-center">
				<div class="text-muted-foreground flex items-center gap-3 text-sm">
					<LoaderCircle class="size-5 animate-spin" />
					Starting {name ? `your ${name} workspace` : 'VS Code'}…
				</div>
			</div>
		{/if}
	</main>
</div>

<Dialog.Root bind:open={sendOpen}>
	<Dialog.Content>
		<form onsubmit={send} class="contents">
			<Dialog.Header>
				<Dialog.Title>{review ? `Update review #${review.id}` : 'Send for review'}</Dialog.Title>
				<Dialog.Description>
					Your changes, saved or not, go {review ? 'to the review' : 'into a review'}. Someone who can merge looks at them and merges them into {branch}.
				</Dialog.Description>
			</Dialog.Header>
			<div class="grid gap-2">
				<Label for="rtitle">What does it do?</Label>
				<Input id="rtitle" bind:value={title} placeholder="Add a sign-up form" maxlength={120} required autofocus />
			</div>
			<div class="grid gap-2">
				<Label for="rnotes">Notes for the reviewer <span class="text-muted-foreground font-normal">(optional)</span></Label>
				<Textarea id="rnotes" bind:value={notes} rows={4} maxlength={5000} placeholder="What to try, what's left to do" />
			</div>
			<Dialog.Footer>
				<Button type="button" variant="outline" onclick={() => (sendOpen = false)}>Cancel</Button>
				<Button type="submit" disabled={sending || !title.trim()}>
					{#if sending}<LoaderCircle class="animate-spin" />Sending…{:else}<Send />{review ? 'Send update' : 'Send'}{/if}
				</Button>
			</Dialog.Footer>
		</form>
	</Dialog.Content>
</Dialog.Root>
</Tooltip.Provider>
