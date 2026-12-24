<script lang="ts">
	// A preview: a thin bar and the running project filling the rest. `w<n>`
	// is someone's work (their workspace, saved or not), `r<n>` a review,
	// `c<n>` a chat's work. With `start` it starts (or refreshes) the preview
	// first, then shows what it prints until the project answers. `compact`
	// is the chat page's side pane: icons only, no logo.
	//
	// The preview lives on its own site (preview.<domain>). The frame loads a
	// one-time link, which signs this browser in there for this preview only.
	import ExternalLink from '@lucide/svelte/icons/external-link';
	import LoaderCircle from '@lucide/svelte/icons/loader-circle';
	import Power from '@lucide/svelte/icons/power';
	import RotateCw from '@lucide/svelte/icons/rotate-cw';
	import ScrollText from '@lucide/svelte/icons/scroll-text';
	import X from '@lucide/svelte/icons/x';
	import { toast } from 'svelte-sonner';
	import Logo from '#lib/components/Logo.svelte';
	import { Button } from '#lib/components/ui/button/index.ts';
	import * as Tooltip from '#lib/components/ui/tooltip/index.ts';
	import { api, type Preview } from '#lib/api.ts';

	let { key, start: startFirst = false, compact = false }: { key: string; start?: boolean; compact?: boolean } = $props();
	const kind = $derived(key.startsWith('r') ? 'review' : key.startsWith('c') ? 'chat' : 'work');
	const num = $derived(Number(key.slice(1)));

	let info = $state<Preview | null>(null);
	let error = $state('');
	let starting = $state(false);
	let frameUrl = $state('');
	let loaded = $state(false);
	let showLog = $state(false);
	let stopped = $state(false);
	let logBox = $state<HTMLPreElement | null>(null);

	const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

	// How long it has been starting, shown while it starts.
	let since = $state(Date.now());
	let tick = $state(Date.now());
	$effect(() => {
		const t = setInterval(() => (tick = Date.now()), 1000);
		return () => clearInterval(t);
	});
	const elapsed = $derived(Math.max(0, Math.floor((tick - since) / 1000)));
	const clock = $derived(`${Math.floor(elapsed / 60)}:${String(elapsed % 60).padStart(2, '0')}`);

	async function start() {
		since = Date.now();
		starting = true;
		error = '';
		stopped = false;
		frameUrl = '';
		loaded = false;
		try {
			const path = kind === 'review' ? `/reviews/${num}/preview` : kind === 'chat' ? `/chats/${num}/preview` : `/workspaces/${num}/preview`;
			await api(path, { method: 'POST' });
		} catch (e) {
			error = (e as Error).message;
		} finally {
			starting = false;
		}
	}

	// Watches the preview: quickly while it starts, slowly once it runs.
	$effect(() => {
		const k = key;
		let gone = false;
		(async () => {
			if (startFirst) await start();
			while (!gone) {
				try {
					const p = await api<Preview>(`/previews/${k}`);
					if (gone) return;
					info = p;
					if (p.ready && !frameUrl && !starting) {
						const { url } = await api<{ url: string }>(`/previews/${k}/open`, { method: 'POST' });
						if (!gone) frameUrl = url;
					}
					stopped = !p.running && !starting;
				} catch (e) {
					if (!gone) error = (e as Error).message;
				}
				await sleep(info?.ready && frameUrl ? 8000 : 1500);
			}
		})();
		return () => (gone = true);
	});

	$effect(() => {
		void info?.log;
		if (logBox) logBox.scrollTop = logBox.scrollHeight;
	});

	/** Runs the latest work (the chat page calls it after each turn). */
	export async function restart() {
		await start();
		info = info ? { ...info, ready: false, running: false, log: '' } : info;
	}

	// Its own tab, signed in with a fresh one-time link: the tab opens at once
	// (so it isn't blocked as a pop-up), loses its way back to this page (so the
	// preview can't steer the console), then goes to the link.
	async function newTab() {
		const w = window.open('', '_blank');
		if (!w) return;
		w.opener = null;
		try {
			const { url } = await api<{ url: string }>(`/previews/${key}/open`, { method: 'POST' });
			w.location.href = url;
		} catch (e) {
			w.close();
			toast.error((e as Error).message);
		}
	}

	async function stop() {
		try {
			await api(`/previews/${key}/stop`, { method: 'POST' });
			stopped = true;
			frameUrl = '';
			toast.success('Preview stopped');
		} catch (e) {
			toast.error((e as Error).message);
		}
	}

	const heading = $derived(info ? (kind === 'work' ? `Your work · ${info.project}` : info.title) : 'Preview');
	const waiting = $derived(!error && !stopped && (!frameUrl || !loaded));
	const status = $derived(
		starting
			? kind !== 'review'
				? 'Taking the latest work…'
				: 'Starting the preview…'
			: info && !info.running
				? 'Starting…'
				: 'Waiting for the project to answer…',
	);
</script>

<svelte:head>{#if !compact}<title>Preview: {heading} · huko {'{c}'}ode</title>{/if}</svelte:head>

<Tooltip.Provider>
<div class="bg-background flex size-full flex-col">
	<header class={compact ? 'flex h-10 shrink-0 items-center gap-1 border-b ps-3 pe-1' : 'flex h-11 shrink-0 items-center gap-2 border-b px-2 md:px-3'}>
		{#if compact}
			<span class={['size-2 shrink-0 rounded-full', info?.ready && frameUrl && !stopped ? 'bg-good' : 'bg-muted-foreground/40']}></span>
			<span class="text-muted-foreground min-w-0 truncate text-sm">{kind === 'chat' ? "Preview of this chat's work" : heading}</span>
		{:else}
			<a href={info?.review ? `/reviews/${info.review}` : '/'} class="flex items-center" aria-label="Back to {'{c}'}ode"><Logo size={20} /></a>
			<span class="text-muted-foreground text-sm max-md:hidden">Preview</span>
			<h1 class="min-w-0 truncate text-base">{heading}</h1>
		{/if}
		{#if waiting}<LoaderCircle class="text-muted-foreground size-4 shrink-0 animate-spin" />{/if}
		<div class="flex-1"></div>
		<Tooltip.Root>
			<Tooltip.Trigger>
				{#snippet child({ props })}
					<Button {...props} variant={compact ? 'ghost' : 'outline'} size={compact ? 'icon-sm' : 'sm'} onclick={restart} disabled={starting}>
						<RotateCw class={starting ? 'animate-spin' : ''} /><span class={compact ? 'sr-only' : 'max-md:hidden'}>{kind === 'review' ? 'Restart' : 'Run latest'}</span>
					</Button>
				{/snippet}
			</Tooltip.Trigger>
			<Tooltip.Content>{kind === 'review' ? 'Start the preview again' : kind === 'chat' ? "Run this chat's latest work" : 'Run your latest work, saved or not'}</Tooltip.Content>
		</Tooltip.Root>
		<Tooltip.Root>
			<Tooltip.Trigger>
				{#snippet child({ props })}
					<Button {...props} variant={showLog ? 'secondary' : 'ghost'} size={compact ? 'icon-sm' : 'sm'} onclick={() => (showLog = !showLog)} aria-pressed={showLog}>
						<ScrollText /><span class={compact ? 'sr-only' : 'max-md:hidden'}>Log</span>
					</Button>
				{/snippet}
			</Tooltip.Trigger>
			<Tooltip.Content>What the project printed</Tooltip.Content>
		</Tooltip.Root>
		{#if frameUrl && info}
			<Tooltip.Root>
				<Tooltip.Trigger>
					{#snippet child({ props })}
						<Button {...props} variant="ghost" size={compact ? 'icon-sm' : 'sm'} onclick={newTab}>
							<ExternalLink /><span class={compact ? 'sr-only' : 'max-md:hidden'}>New tab</span>
						</Button>
					{/snippet}
				</Tooltip.Trigger>
				<Tooltip.Content>Open the preview in its own tab</Tooltip.Content>
			</Tooltip.Root>
		{/if}
		{#if info?.running}
			<Tooltip.Root>
				<Tooltip.Trigger>
					{#snippet child({ props })}
						<Button {...props} variant="ghost" size={compact ? 'icon-sm' : 'sm'} onclick={stop}>
							<Power /><span class={compact ? 'sr-only' : 'max-md:hidden'}>Stop</span>
						</Button>
					{/snippet}
				</Tooltip.Trigger>
				<Tooltip.Content>Stop the preview. It also stops by itself after 20 minutes unused.</Tooltip.Content>
			</Tooltip.Root>
		{/if}
	</header>

	<main class="relative min-h-0 flex-1">
		{#if frameUrl && !stopped}
			<iframe src={frameUrl} title="Preview: {heading}" class="absolute inset-0 size-full border-0 bg-white" onload={() => (loaded = true)}></iframe>
		{/if}

		{#if error || stopped || waiting}
			<div class="bg-background absolute inset-0 flex flex-col items-center justify-center gap-4 p-4 md:p-6">
				{#if error}
					<p class="text-destructive max-w-lg text-center text-sm">{error}</p>
					<Button onclick={restart}>Try again</Button>
				{:else if stopped}
					<p class="text-muted-foreground max-w-lg text-center text-sm">
						{#if info?.exit_code != null && info.exit_code !== 0}
							The preview stopped with exit code {info.exit_code}. The log below says why.
						{:else if info?.exit_code === 0}
							The preview command finished, so nothing is serving the project. It needs to keep running, like a dev server.
						{:else}
							The preview isn't running.
						{/if}
					</p>
					<Button onclick={restart}><RotateCw />Start it again</Button>
				{:else}
					<div class="text-muted-foreground flex items-center gap-3 text-sm"><LoaderCircle class="size-5 animate-spin" />{status}<span class="tabular-nums">{clock}</span></div>
					{#if elapsed >= 20}
						<p class="text-muted-foreground max-w-md text-center text-xs">The first preview installs the project's packages, which can take a few minutes. Later ones start faster.</p>
					{/if}
				{/if}
				{#if info?.log && !showLog}
					<pre bind:this={logBox} class="bg-muted text-muted-foreground max-h-[50vh] w-full max-w-3xl overflow-auto rounded-md border p-3 font-mono text-xs whitespace-pre-wrap">{info.log}</pre>
				{/if}
			</div>
		{/if}

		{#if showLog}
			<section class="bg-background absolute inset-x-0 bottom-0 flex h-[45%] flex-col border-t shadow-lg" aria-label="Log">
				<div class="flex h-9 shrink-0 items-center gap-2 border-b ps-3 pe-1">
					<span class="text-sm font-medium">Log</span>
					<span class="text-muted-foreground truncate text-xs">last 300 lines</span>
					<div class="flex-1"></div>
					<Button variant="ghost" size="icon-sm" onclick={() => (showLog = false)} aria-label="Close the log"><X /></Button>
				</div>
				<pre bind:this={logBox} class="text-muted-foreground min-h-0 flex-1 overflow-auto p-3 font-mono text-xs whitespace-pre-wrap">{info?.log || 'Nothing printed yet.'}</pre>
			</section>
		{/if}
	</main>
</div>
</Tooltip.Provider>
