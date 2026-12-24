<script lang="ts">
	// Chat with an agent about one project (M6). Each chat is its own piece of
	// work, with its own preview and review. Chat-only members see only the
	// agent's filtered replies; everyone else sees every step too. On a
	// computer: chats on the left, the chat, the preview on the right. On a
	// phone: three icon tabs, and a slide-up menu for the rest.
	// `?c=<id>` is the open chat; without it, a new one.
	import { goto } from '$app/navigation';
	import { page } from '$app/state';
	import ArrowUp from '@lucide/svelte/icons/arrow-up';
	import Check from '@lucide/svelte/icons/check';
	import ChevronDown from '@lucide/svelte/icons/chevron-down';
	import ChevronLeft from '@lucide/svelte/icons/chevron-left';
	import CircleAlert from '@lucide/svelte/icons/circle-alert';
	import Ellipsis from '@lucide/svelte/icons/ellipsis';
	import FilePen from '@lucide/svelte/icons/file-pen';
	import FileSearch from '@lucide/svelte/icons/file-search';
	import GitMerge from '@lucide/svelte/icons/git-merge';
	import GitPullRequest from '@lucide/svelte/icons/git-pull-request';
	import History from '@lucide/svelte/icons/history';
	import ListTodo from '@lucide/svelte/icons/list-todo';
	import MessagesSquare from '@lucide/svelte/icons/messages-square';
	import MonitorPlay from '@lucide/svelte/icons/monitor-play';
	import PanelRight from '@lucide/svelte/icons/panel-right';
	import Plus from '@lucide/svelte/icons/plus';
	import Search from '@lucide/svelte/icons/search';
	import Send from '@lucide/svelte/icons/send';
	import Sparkles from '@lucide/svelte/icons/sparkles';
	import Square from '@lucide/svelte/icons/square';
	import SquareTerminal from '@lucide/svelte/icons/square-terminal';
	import Wallet from '@lucide/svelte/icons/wallet';
	import Wrench from '@lucide/svelte/icons/wrench';
	import { toast } from 'svelte-sonner';
	import Logo from '#lib/components/Logo.svelte';
	import PreviewView from '#lib/components/PreviewView.svelte';
	import { Badge } from '#lib/components/ui/badge/index.ts';
	import { Button } from '#lib/components/ui/button/index.ts';
	import * as Dialog from '#lib/components/ui/dialog/index.ts';
	import * as DropdownMenu from '#lib/components/ui/dropdown-menu/index.ts';
	import { Input } from '#lib/components/ui/input/index.ts';
	import { Label } from '#lib/components/ui/label/index.ts';
	import * as Sheet from '#lib/components/ui/sheet/index.ts';
	import { Textarea } from '#lib/components/ui/textarea/index.ts';
	import * as Tooltip from '#lib/components/ui/tooltip/index.ts';
	import { api, type Chat, type ChatItem, type ChatList, type ChatRow } from '#lib/api.ts';
	import { money } from '#lib/format.ts';
	import { markdown } from '#lib/markdown.ts';
	import { cn } from '#lib/utils.ts';

	const projectId = $derived(Number(page.params.id));
	const chatId = $derived(Number(page.url.searchParams.get('c')) || null);

	let list = $state<ChatList | null>(null);
	let listError = $state('');
	let chat = $state<Chat | null>(null);
	let items = $state<ChatItem[]>([]);
	let chatError = $state('');
	let text = $state('');
	let sending = $state(false);
	let picked = $state<string | null>(null);
	let tab = $state<'chat' | 'preview' | 'chats'>('chat');
	let showPreview = $state(true);
	let menu = $state(false);
	let modelMenu = $state(false);
	let sendOpen = $state(false);
	let reviewTitle = $state('');
	let reviewBody = $state('');
	let reviewSending = $state(false);
	let openSteps = $state<Record<number, boolean>>({});
	let scroller = $state<HTMLDivElement | null>(null);
	let box = $state<HTMLTextAreaElement | null>(null);
	let preview = $state<{ restart: () => Promise<void> } | null>(null);
	// Cuts the open chat's wait short (after sending something).
	let wake: (() => void) | null = null;
	const kick = () => wake?.();
	const nap = (ms: number) =>
		new Promise<void>((r) => {
			const t = setTimeout(r, ms);
			wake = () => (clearTimeout(t), r());
		});
	// A computer shows the preview beside the chat; a phone in its own tab.
	let wide = $state(true);
	$effect(() => {
		const q = matchMedia('(min-width: 768px)');
		wide = q.matches;
		const on = () => (wide = q.matches);
		q.addEventListener('change', on);
		return () => q.removeEventListener('change', on);
	});
	const chatOnly = $derived(list?.chat_only ?? chat?.chat_only ?? true);
	const busy = $derived(chat?.busy ?? false);
	const model = $derived(picked ?? chat?.model ?? list?.default_model ?? null);
	const modelAgent = $derived(list?.models.find((m) => m.name === model)?.agent ?? '');
	const noModels = $derived(!!list && list.models.length === 0);
	const left = $derived(list && list.budget_cents != null ? Math.max(0, list.budget_cents * 10_000 - list.spent) : null);
	const leftText = $derived(left == null ? '' : left === 0 ? 'No AI budget left' : `${money(left)} left`);
	const worked = $derived(items.some((i) => i.kind === 'done'));
	const canPreview = $derived(!!list?.has_preview && !!chat && worked);
	const review = $derived(chat?.review ?? null);
	const openReview = $derived(review?.state === 'open' ? review : null);

	// The list: on load, after each turn, and every so often (another tab).
	async function loadList() {
		try {
			list = await api<ChatList>(`/projects/${projectId}/chats`);
			listError = '';
		} catch (e) {
			listError = (e as Error).message;
		}
	}
	$effect(() => {
		void projectId;
		loadList();
		const t = setInterval(loadList, 30_000);
		return () => clearInterval(t);
	});

	// The open chat: new items quickly while it works, slowly otherwise.
	$effect(() => {
		const id = chatId;
		chat = null;
		items = [];
		chatError = '';
		picked = null;
		openSteps = {};
		if (!id) return;
		let gone = false;
		let after = 0;
		let wasBusy = false;
		(async () => {
			while (!gone) {
				try {
					const c = await api<Chat>(`/chats/${id}?after=${after}`);
					if (gone) return;
					if (c.items.length) {
						const near = !scroller || scroller.scrollHeight - scroller.scrollTop - scroller.clientHeight < 120;
						items = [...items, ...c.items];
						after = c.items[c.items.length - 1].id;
						if (near) requestAnimationFrame(() => scroller?.scrollTo({ top: scroller.scrollHeight }));
					}
					chat = c;
					chatError = '';
					// A turn just ended: the list's state, and the preview shows
					// the new work.
					if (wasBusy && !c.busy) {
						loadList();
						preview?.restart();
					}
					wasBusy = c.busy;
				} catch (e) {
					if (!gone) chatError = (e as Error).message;
				}
				await nap(wasBusy ? 1500 : 8000);
			}
		})();
		return () => (gone = true);
	});

	// A clock while it works.
	let now = $state(Date.now() / 1000);
	$effect(() => {
		const t = setInterval(() => (now = Date.now() / 1000), 1000);
		return () => clearInterval(t);
	});
	const clock = (secs: number) => `${Math.floor(secs / 60)}:${String(Math.floor(secs % 60)).padStart(2, '0')}`;

	// Items grouped into turns: what the person asked, then what came back.
	type Turn = { me: ChatItem | null; steps: ChatItem[]; texts: ChatItem[]; end: ChatItem | null };
	const turns = $derived.by(() => {
		const out: Turn[] = [];
		for (const i of items) {
			if (i.kind === 'me' || !out.length) out.push({ me: null, steps: [], texts: [], end: null });
			const t = out[out.length - 1];
			if (i.kind === 'me') t.me = i;
			else if (i.kind === 'step') t.steps.push(i);
			else if (i.kind === 'text') t.texts.push(i);
			else t.end = i;
		}
		return out;
	});
	const done = (t: Turn) => {
		try {
			return JSON.parse(t.end?.text ?? '{}') as { secs?: number; steps?: number };
		} catch {
			return {};
		}
	};
	const stepIcon = (s: string) =>
		s.startsWith('Edited') ? FilePen : s.startsWith('Read') ? FileSearch : s.startsWith('Ran') ? SquareTerminal : s.startsWith('Searched') ? Search : s.startsWith('Updated its plan') ? ListTodo : Wrench;
	const edited = (t: Turn) => new Set(t.steps.filter((s) => s.text.startsWith('Edited ')).map((s) => s.text)).size;
	const lastStep = $derived(turns.at(-1)?.steps.at(-1)?.text ?? '');

	async function send() {
		const message = text.trim();
		if (!message || sending || busy) return;
		sending = true;
		try {
			if (!chatId) {
				const { id } = await api<{ id: number }>(`/projects/${projectId}/chats`, { body: { message, model } });
				text = '';
				await goto(`?c=${id}`, { reset: false });
				loadList();
			} else {
				await api(`/chats/${chatId}/messages`, { body: { message, model } });
				text = '';
				kick();
			}
		} catch (e) {
			toast.error((e as Error).message);
		} finally {
			sending = false;
		}
	}

	function onKey(e: KeyboardEvent) {
		// Enter sends on a computer; on a phone it's a new line (the arrow sends).
		if (e.key === 'Enter' && !e.shiftKey && !e.isComposing && !matchMedia('(pointer: coarse)').matches) {
			e.preventDefault();
			send();
		}
	}

	async function stop() {
		if (!chatId) return;
		try {
			await api(`/chats/${chatId}/stop`, { method: 'POST' });
		} catch (e) {
			toast.error((e as Error).message);
		}
	}

	function newChat() {
		tab = 'chat';
		goto(page.url.pathname, { reset: false }).then(() => box?.focus());
	}

	function openChat(c: ChatRow) {
		tab = 'chat';
		goto(`?c=${c.id}`, { reset: false });
	}

	function askSend() {
		menu = false;
		reviewTitle = chat?.title ?? '';
		reviewBody = '';
		sendOpen = true;
	}

	async function sendForReview(e: SubmitEvent) {
		e.preventDefault();
		if (!chatId) return;
		reviewSending = true;
		try {
			const r = await api<{ id: number; updated: boolean }>(`/chats/${chatId}/send`, { body: { title: reviewTitle, body: reviewBody } });
			sendOpen = false;
			toast.success(r.updated ? `Review #${r.id} updated` : `Sent for review as #${r.id}`);
			kick();
			loadList();
		} catch (err) {
			toast.error((err as Error).message);
		} finally {
			reviewSending = false;
		}
	}

	function pickModel(name: string) {
		picked = name;
		modelMenu = false;
		menu = false;
	}

	const suggestions = ['Fix something that looks wrong on phones', 'Add a new page', 'Explain what the app does'];
	const title = $derived(chatId ? (chat?.title ?? '') : 'New chat');
	const projectName = $derived(list?.project.name ?? chat?.project ?? '');
	const sendLabel = $derived(openReview ? 'Update review' : 'Send for review');
	const canSendWork = $derived(!!list?.can_send && !!chat && worked && !busy);
</script>

<svelte:head><title>{title || 'Chat'} · huko {'{c}'}ode</title></svelte:head>

{#snippet reviewBadge(r: ChatRow['review'])}
	{#if r?.state === 'open'}
		<Badge variant="secondary" class="gap-1"><GitPullRequest />#{r.id}</Badge>
	{:else if r?.state === 'merged'}
		<Badge class="bg-good/15 text-good gap-1 border-transparent"><GitMerge />Merged</Badge>
	{:else if r?.state === 'closed'}
		<Badge variant="outline">Closed</Badge>
	{:else}
		<Badge variant="outline">Not sent</Badge>
	{/if}
{/snippet}

{#snippet chatList()}
	<div class="grid gap-0.5 p-2">
		{#each list?.chats ?? [] as c (c.id)}
			<button type="button" class={cn('hover:bg-muted grid gap-1 rounded-md px-3 py-2 text-start', c.id === chatId && 'bg-muted')} onclick={() => openChat(c)}>
				<span class="truncate text-sm font-medium">{c.title}</span>
				<span class="text-muted-foreground flex items-center gap-2 text-xs">
					{#if c.busy}<span class="bg-primary size-2 animate-pulse rounded-full"></span>Working{:else}{@render reviewBadge(c.review)}{/if}
				</span>
			</button>
		{:else}
			<p class="text-muted-foreground px-3 py-2 text-sm">{listError || 'No chats yet.'}</p>
		{/each}
	</div>
{/snippet}

{#snippet working()}
	<div class="text-muted-foreground flex min-w-0 items-center gap-2 text-sm" role="status">
		<span class="relative flex size-2.5 shrink-0"><span class="bg-primary absolute inline-flex size-full animate-ping rounded-full opacity-75"></span><span class="bg-primary relative inline-flex size-2.5 rounded-full"></span></span>
		<span class="truncate">{chatOnly || !lastStep ? 'Working on it' : lastStep}</span>
		{#if chat?.since}<span class="shrink-0 tabular-nums">{clock(now - chat.since)}</span>{/if}
	</div>
{/snippet}

{#snippet thread()}
	{#if !chatId}
		<div class="mx-auto flex h-full w-full max-w-2xl flex-col justify-end gap-3 px-4 pb-4 md:justify-center">
			<p class="font-heading text-xl">What should we change in <span class="text-link">{projectName}</span>?</p>
			<div class={cn('flex flex-wrap gap-2', (list?.sees_nothing || noModels) && 'hidden')}>
				{#each suggestions as s (s)}
					<button type="button" class="hover:bg-muted rounded-full border px-3 py-1.5 text-start text-sm" onclick={() => ((text = s), box?.focus())}>{s}</button>
				{/each}
			</div>
		</div>
	{:else if chatError && !chat}
		<div class="flex h-full items-center justify-center p-4"><p class="text-destructive text-sm">{chatError}</p></div>
	{:else}
		<div class="mx-auto flex w-full max-w-2xl flex-col gap-5 px-4 py-5">
			{#each turns as t, n (t.me?.id ?? `t${n}`)}
				{const last = $derived(n === turns.length - 1)}
				{#if t.me}
					<div class="bg-muted ms-auto max-w-[85%] rounded-2xl rounded-br-md px-4 py-2.5 text-[15px] break-words whitespace-pre-wrap">{t.me.text}</div>
				{/if}
				{#if t.end || t.steps.length || t.texts.length}
					<div class="grid min-w-0 gap-3">
						{#if t.end?.kind === 'done'}
							{const d = $derived(done(t))}
							{const open = $derived(openSteps[n] ?? false)}
							<button
								type="button"
								class="text-muted-foreground hover:text-foreground flex items-start gap-2 text-start text-sm disabled:hover:text-current"
								disabled={chatOnly || !t.steps.length}
								onclick={() => (openSteps[n] = !open)}
								aria-expanded={chatOnly ? undefined : open}
							>
								<Check class="text-good mt-0.5 size-4 shrink-0" />
								<span>
									Worked for {clock(d.secs ?? 0)}{#if !chatOnly && t.steps.length}{' · '}{t.steps.length} {t.steps.length === 1 ? 'step' : 'steps'}{#if edited(t)}{' · '}{edited(t)} {edited(t) === 1 ? 'file' : 'files'} changed{/if}{/if}
								</span>
								{#if !chatOnly && t.steps.length}<ChevronDown class={cn('mt-0.5 size-4 shrink-0 transition-transform', open && 'rotate-180')} />{/if}
							</button>
						{/if}
						{#if !chatOnly && t.steps.length && ((last && busy && !t.end) || openSteps[n])}
							<ul class="border-border ms-2 grid gap-1.5 border-s ps-4 text-sm">
								{#each t.steps as s (s.id)}
									{const Icon = $derived(stepIcon(s.text))}
									<li class="flex min-w-0 items-center gap-2">
										<Icon class="text-muted-foreground size-4 shrink-0" />
										<span class="truncate font-mono text-[13px]">{s.text}</span>
									</li>
								{/each}
							</ul>
						{/if}
						{#each t.texts as x (x.id)}
							<div class="chat-md grid min-w-0 gap-2 text-[15px] leading-relaxed break-words">{@html markdown(x.text)}</div>
						{/each}
						{#if t.end?.kind === 'error'}
							<p class="text-destructive flex items-start gap-2 text-sm whitespace-pre-wrap"><CircleAlert class="mt-0.5 size-4 shrink-0" /><span class="min-w-0 break-words">{t.end.text}</span></p>
						{/if}
						{#if last && !busy && t.end && (canPreview || canSendWork)}
							<div class="flex flex-wrap gap-2">
								{#if canPreview}
									<Button variant="outline" size="sm" class="md:hidden" onclick={() => (tab = 'preview')}><MonitorPlay />Preview</Button>
								{/if}
								{#if canSendWork}
									<Button variant="outline" size="sm" onclick={askSend}><Send />{sendLabel}</Button>
								{/if}
							</div>
						{/if}
					</div>
				{/if}
			{/each}
			{#if busy}{@render working()}{/if}
		</div>
	{/if}
{/snippet}

{#snippet composer()}
	<div class="md:mx-auto md:mb-4 md:w-[calc(100%-2rem)] md:max-w-2xl">
		{#if list?.sees_nothing}
			<p class="text-muted-foreground border-t px-4 py-3 text-sm md:rounded-2xl md:border">None of this project's folders are open to you yet. Ask the owner to open some.</p>
		{:else if noModels}
			<p class="text-muted-foreground border-t px-4 py-3 text-sm md:rounded-2xl md:border">No AI model is set up for you yet. Ask the owner to add one.</p>
		{:else}
			<form class="bg-background md:bg-muted/40 flex items-end gap-2 border-t p-2 md:rounded-2xl md:border" onsubmit={(e) => (e.preventDefault(), send())}>
				<textarea
					bind:this={box}
					bind:value={text}
					rows="1"
					maxlength="20000"
					onkeydown={onKey}
					placeholder={chatId ? 'Ask for a change' : 'Describe the change'}
					aria-label="Message"
					class="placeholder:text-muted-foreground field-sizing-content max-h-40 min-h-10 flex-1 resize-none bg-transparent px-2 py-2 text-[16px] outline-none"
				></textarea>
				{#if busy}
					<Button variant="outline" size="icon" class="rounded-full" aria-label="Stop" onclick={stop}><Square class="fill-current" /></Button>
				{:else}
					<Button type="submit" size="icon" class="rounded-full" disabled={!text.trim() || sending || left === 0} aria-label="Send"><ArrowUp /></Button>
				{/if}
			</form>
		{/if}
	</div>
{/snippet}

{#snippet previewPane()}
	{#if canPreview && chat}
		{#key chat.id}<PreviewView bind:this={preview} key="c{chat.id}" start compact />{/key}
	{:else}
		<div class="text-muted-foreground flex h-full items-center justify-center p-6 text-center text-sm">
			{list && !list.has_preview ? "This project's preview isn't set up yet." : 'The preview shows up after the first change.'}
		</div>
	{/if}
{/snippet}

{#snippet modelItems()}
	{#each list?.models ?? [] as m (m.name)}
		<DropdownMenu.Item onSelect={() => pickModel(m.name)} class="gap-2">
			<Check class={cn('size-4', m.name !== model && 'invisible')} />
			<span class="font-mono text-[13px]">{m.name}</span>
			<span class="text-muted-foreground ms-auto ps-4 text-xs">{m.agent}</span>
		</DropdownMenu.Item>
	{/each}
{/snippet}

<Tooltip.Provider>
	<div class="bg-background fixed inset-0 flex flex-col">
		<header class="flex h-12 shrink-0 items-center gap-2 border-b px-2 md:h-11 md:px-3">
			<a href="/" class="text-muted-foreground hover:text-foreground flex h-9 items-center rounded-md md:pe-2" aria-label="Back to projects">
				<ChevronLeft class="size-5" /><span class="text-sm max-md:hidden">Projects</span>
			</a>
			<div class="bg-border h-5 w-px max-md:hidden"></div>
			<span class="flex shrink-0 max-md:hidden"><Logo size={20} /></span>
			<div class="grid min-w-0 leading-tight md:flex md:items-center md:gap-2">
				<h1 class="truncate text-[15px] md:text-base">{title}</h1>
				<span class="text-muted-foreground truncate text-xs md:text-sm">{projectName}</span>
			</div>
			<div class="flex-1"></div>
			<!-- Computer only -->
			{#if list && list.models.length}
				<DropdownMenu.Root>
					<DropdownMenu.Trigger class="text-muted-foreground hover:bg-muted flex h-8 items-center gap-1.5 rounded-md px-2 text-sm max-md:hidden" title={modelAgent ? `Runs with ${modelAgent}` : undefined}>
						<Sparkles class="size-4" />{model}<ChevronDown class="size-3.5" />
					</DropdownMenu.Trigger>
					<DropdownMenu.Content align="end" class="min-w-64">{@render modelItems()}</DropdownMenu.Content>
				</DropdownMenu.Root>
			{/if}
			{#if leftText}
				<span class={cn('flex items-center gap-1.5 px-1 text-sm tabular-nums max-md:hidden', left === 0 ? 'text-warn' : 'text-muted-foreground')}><Wallet class="size-4" />{leftText}</span>
			{/if}
			{#if canSendWork}
				<Button size="sm" class="max-md:hidden" onclick={askSend}><Send />{sendLabel}</Button>
			{:else if review}
				<span class="max-md:hidden">{@render reviewBadge(review)}</span>
			{/if}
			{#if list?.has_preview}
				<Tooltip.Root>
					<Tooltip.Trigger>
						{#snippet child({ props })}
							<Button {...props} variant={showPreview ? 'secondary' : 'ghost'} size="sm" class="max-md:hidden" onclick={() => (showPreview = !showPreview)} aria-pressed={showPreview}><PanelRight />Preview</Button>
						{/snippet}
					</Tooltip.Trigger>
					<Tooltip.Content>Show or hide the preview</Tooltip.Content>
				</Tooltip.Root>
			{/if}
			<!-- Phone only -->
			<Button variant="ghost" size="icon" class="md:hidden" aria-label="New chat" onclick={newChat}><Plus class="size-5" /></Button>
			<Button variant="ghost" size="icon" class="md:hidden" aria-label="More" onclick={() => (menu = true)}><Ellipsis class="size-5" /></Button>
		</header>

		<div class="flex min-h-0 flex-1">
			<aside class="bg-sidebar flex w-64 shrink-0 flex-col border-e max-md:hidden">
				<div class="p-2 pb-0"><Button variant="outline" class="w-full justify-start" onclick={newChat}><Plus />New chat</Button></div>
				<div class="min-h-0 flex-1 overflow-auto">{@render chatList()}</div>
			</aside>

			<main class={cn('flex min-w-0 flex-1 flex-col', tab !== 'chat' && 'max-md:hidden')}>
				<div bind:this={scroller} class="min-h-0 flex-1 overflow-auto">{@render thread()}</div>
				{@render composer()}
			</main>

			<!-- The preview runs only while shown: beside the chat on a computer, its tab on a phone. -->
			{#if wide ? showPreview && list?.has_preview && chatId : tab === 'preview'}
				<section class={wide ? 'w-[42%] shrink-0 border-s' : 'min-w-0 flex-1'}>{@render previewPane()}</section>
			{/if}
			{#if tab === 'chats'}
				<section class="min-w-0 flex-1 overflow-auto md:hidden">{@render chatList()}</section>
			{/if}
		</div>

		<nav class="bg-background flex h-[calc(3.5rem+env(safe-area-inset-bottom))] shrink-0 border-t pb-[env(safe-area-inset-bottom)] md:hidden" aria-label="Chat">
			{#each [{ id: 'chat', label: 'Chat', icon: MessagesSquare }, { id: 'preview', label: 'Preview', icon: MonitorPlay }, { id: 'chats', label: 'Chats', icon: History }] as t (t.id)}
				<button
					type="button"
					class={cn('flex flex-1 flex-col items-center justify-center gap-0.5 text-[11px] font-medium', tab === t.id ? 'text-link' : 'text-muted-foreground')}
					aria-current={tab === t.id ? 'page' : undefined}
					onclick={() => (tab = t.id as typeof tab)}
				>
					<t.icon class="size-5" /><span>{t.label}</span>
				</button>
			{/each}
		</nav>
	</div>

	<!-- Phone: the ⋯ menu slides up -->
	<Sheet.Root bind:open={menu}>
		<Sheet.Content side="bottom" class="gap-0 rounded-t-xl pb-[calc(0.5rem+env(safe-area-inset-bottom))]" showCloseButton={false}>
			<Sheet.Header class="border-b">
				<Sheet.Title class="truncate text-sm">{title}</Sheet.Title>
				<Sheet.Description class="text-xs">{projectName}{#if chat}{' · '}{review ? (review.state === 'open' ? `review #${review.id}` : review.state) : 'not sent yet'}{/if}</Sheet.Description>
			</Sheet.Header>
			<div class="grid py-1">
				{#if canSendWork}
					<button type="button" class="hover:bg-muted flex h-12 items-center gap-3 px-4 text-start" onclick={askSend}><Send class="text-muted-foreground size-5" />{sendLabel}</button>
				{/if}
				{#if list && list.models.length}
					<button type="button" class="hover:bg-muted flex h-12 items-center gap-3 px-4 text-start" onclick={() => (modelMenu = !modelMenu)} aria-expanded={modelMenu}>
						<Sparkles class="text-muted-foreground size-5" />Model<span class="text-muted-foreground ms-auto truncate font-mono text-[13px]">{model}</span>
					</button>
					{#if modelMenu}
						<div class="grid max-h-64 overflow-auto border-y">
							{#each list.models as m (m.name)}
								<button type="button" class="hover:bg-muted flex h-11 items-center gap-3 ps-12 pe-4 text-start" onclick={() => pickModel(m.name)}>
									<span class="truncate font-mono text-[13px]">{m.name}</span>
									{#if m.name === model}<Check class="text-link ms-auto size-4 shrink-0" />{/if}
								</button>
							{/each}
						</div>
					{/if}
				{/if}
				{#if list && list.budget_cents != null}
					<div class="flex h-12 items-center gap-3 px-4"><Wallet class="text-muted-foreground size-5" />AI budget<span class="text-muted-foreground ms-auto text-sm tabular-nums">{money(left ?? 0)} of {money(list.budget_cents * 10_000)} left</span></div>
				{/if}
			</div>
		</Sheet.Content>
	</Sheet.Root>

	<Dialog.Root bind:open={sendOpen}>
		<Dialog.Content class="sm:max-w-lg">
			<form class="grid gap-4" onsubmit={sendForReview}>
				<Dialog.Header>
					<Dialog.Title>{openReview ? `Update review #${openReview.id}` : 'Send for review'}</Dialog.Title>
					<Dialog.Description>
						{openReview ? "It gets this chat's latest work." : "Someone on the team checks this chat's work before it goes in."}
					</Dialog.Description>
				</Dialog.Header>
				{#if !openReview}
					<div class="grid gap-2">
						<Label for="rv-title">Title</Label>
						<Input id="rv-title" bind:value={reviewTitle} maxlength={120} required />
					</div>
				{/if}
				<div class="grid gap-2">
					<Label for="rv-body">{openReview ? 'What changed (optional)' : 'Notes for the reviewer (optional)'}</Label>
					<Textarea id="rv-body" bind:value={reviewBody} maxlength={5000} class="max-h-60" />
				</div>
				<Dialog.Footer>
					<Button type="button" variant="ghost" onclick={() => (sendOpen = false)}>Cancel</Button>
					<Button type="submit" disabled={reviewSending || (!openReview && !reviewTitle.trim())}><Send />{openReview ? 'Update' : 'Send'}</Button>
				</Dialog.Footer>
			</form>
		</Dialog.Content>
	</Dialog.Root>
</Tooltip.Provider>

<style>
	.chat-md :global(code) {
		font-family: var(--font-mono, ui-monospace, monospace);
		font-size: 0.875em;
		background: var(--muted);
		border-radius: 0.25rem;
		padding: 0.1em 0.3em;
	}
	.chat-md :global(pre) {
		background: var(--muted);
		border-radius: 0.5rem;
		padding: 0.75rem;
		overflow-x: auto;
		font-size: 13px;
	}
	.chat-md :global(pre code) {
		background: none;
		padding: 0;
	}
	.chat-md :global(ul) {
		list-style: disc;
		padding-inline-start: 1.25rem;
	}
	.chat-md :global(ol) {
		list-style: decimal;
		padding-inline-start: 1.25rem;
	}
</style>
