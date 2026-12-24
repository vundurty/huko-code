<script lang="ts">
	// One review: what happened (conversation), its commits, and the changes
	// file by file. People who can merge approve, ask for changes or merge;
	// merging pushes to GitHub, so it asks first.
	import { page } from '$app/state';
	import Check from '@lucide/svelte/icons/check';
	import CircleAlert from '@lucide/svelte/icons/circle-alert';
	import CircleDashed from '@lucide/svelte/icons/circle-dashed';
	import ScrollText from '@lucide/svelte/icons/scroll-text';
	import CircleX from '@lucide/svelte/icons/circle-x';
	import GitMerge from '@lucide/svelte/icons/git-merge';
	import LoaderCircle from '@lucide/svelte/icons/loader-circle';
	import MessageSquare from '@lucide/svelte/icons/message-square';
	import RefreshCw from '@lucide/svelte/icons/refresh-cw';
	import RotateCcw from '@lucide/svelte/icons/rotate-ccw';
	import Send from '@lucide/svelte/icons/send';
	import TriangleAlert from '@lucide/svelte/icons/triangle-alert';
	import { toast } from 'svelte-sonner';
	import DiffView from '#lib/components/DiffView.svelte';
	import PageHeader from '#lib/components/PageHeader.svelte';
	import { Badge } from '#lib/components/ui/badge/index.ts';
	import Play from '@lucide/svelte/icons/play';
	import { Button } from '#lib/components/ui/button/index.ts';
	import * as Dialog from '#lib/components/ui/dialog/index.ts';
	import * as Tabs from '#lib/components/ui/tabs/index.ts';
	import { Textarea } from '#lib/components/ui/textarea/index.ts';
	import { api, type Review, type ReviewEvent } from '#lib/api.ts';
	import { parseDiff, type DiffFile } from '#lib/diff.ts';
	import { ago } from '#lib/format.ts';
	import { cn } from '#lib/utils.ts';

	const id = $derived(Number(page.params.id));
	let r = $state<Review | null>(null);
	let error = $state('');
	let tab = $state('conversation');
	let text = $state('');
	let busy = $state('');
	let confirming = $state(false);
	let diff = $state<{ files: DiffFile[]; cut: boolean } | null>(null);
	let diffError = $state('');

	function load() {
		return api<Review>(`/reviews/${id}`)
			.then((d) => (r = d))
			.catch((e) => (error = e.message));
	}
	$effect(() => {
		void id;
		r = null;
		diff = null;
		error = '';
		load();
	});
	$effect(() => {
		if (tab !== 'files' || diff || !r) return;
		const head = r.head;
		api<{ diff: string; cut: boolean }>(`/reviews/${id}/diff`)
			.then((d) => r?.head === head && (diff = { files: parseDiff(d.diff), cut: d.cut }))
			.catch((e) => (diffError = e.message));
	});

	// While checks run, look again every few seconds.
	$effect(() => {
		if (r?.checks?.state !== 'running') return;
		const t = setInterval(load, 4000);
		return () => clearInterval(t);
	});
	const chk = $derived(r?.checks ?? null);
	const checksBad = $derived(!!r?.checks && !r.checks.old && (r.checks.state === 'failed' || r.checks.state === 'error'));
	function duration(s: number | null) {
		if (s == null) return '';
		return s < 60 ? `${s} s` : `${Math.floor(s / 60)} min ${s % 60} s`;
	}
	let logOpen = $state(false);
	let log = $state<string | null>(null);
	async function showLog() {
		log = null;
		logOpen = true;
		try {
			log = (await api<{ log: string }>(`/reviews/${id}/checks/log`)).log || '(It printed nothing.)';
		} catch (e) {
			log = (e as Error).message;
		}
	}
	async function rerun() {
		busy = 'checks';
		try {
			await api(`/reviews/${id}/checks`, { method: 'POST' });
			await load();
		} catch (e) {
			toast.error((e as Error).message);
		} finally {
			busy = '';
		}
	}

	const added = $derived(r?.files.reduce((n, f) => n + (f.added ?? 0), 0) ?? 0);
	const removed = $derived(r?.files.reduce((n, f) => n + (f.removed ?? 0), 0) ?? 0);
	const plural = (n: number, one: string, many = `${one}s`) => `${n} ${n === 1 ? one : many}`;

	async function act(kind: 'comment' | 'approve' | 'changes' | 'close' | 'reopen' | 'merge', ok: string) {
		busy = kind;
		try {
			await api(`/reviews/${id}/${kind}`, { method: 'POST', body: { text } });
			if (kind !== 'close' && kind !== 'reopen') text = '';
			toast.success(ok);
			confirming = false;
			diff = null;
			await load();
		} catch (e) {
			toast.error((e as Error).message);
		} finally {
			busy = '';
		}
	}

	const verbs: Record<ReviewEvent['kind'], string> = {
		sent: 'sent it for review',
		updated: 'sent an update',
		comment: 'commented',
		approved: 'approved it',
		changes: 'asked for changes',
		merged: 'merged it',
		closed: 'closed it',
		reopened: 'reopened it',
	};
	const icons = { sent: Send, updated: RefreshCw, comment: MessageSquare, approved: Check, changes: CircleAlert, merged: GitMerge, closed: CircleX, reopened: RotateCcw };
	const timeline = $derived(r?.events.map((e) => ({ ...e, Icon: icons[e.kind] })) ?? []);
	const tone = (k: ReviewEvent['kind']) =>
		k === 'approved' || k === 'merged' ? 'text-good' : k === 'changes' ? 'text-warn' : k === 'closed' ? 'text-destructive' : 'text-muted-foreground';
</script>

<svelte:head><title>{r ? `#${r.id} ${r.title}` : 'Review'} · huko {'{c}'}ode</title></svelte:head>

<PageHeader title={r?.title ?? 'Review'} description={r ? `#${r.id} · ${r.project}` : undefined} back={{ href: '/reviews', label: 'Reviews' }}>
	{#snippet actions()}
		{#if r?.can.preview}
			<Button variant="outline" href="/previews/r{r.id}?start=1" target="huko-preview-r{r.id}"><Play />Preview</Button>
		{/if}
	{/snippet}
</PageHeader>

<div class="flex w-full max-w-5xl flex-col gap-4 p-4 md:p-6">
	{#if error}
		<p class="text-destructive text-sm">{error}</p>
	{:else if !r}
		<div class="text-muted-foreground flex items-center gap-2 text-sm"><LoaderCircle class="size-4 animate-spin" /> Loading…</div>
	{:else}
		<div class="flex flex-wrap items-center gap-2 text-sm">
			{#if r.state === 'merged'}
				<Badge class="bg-good/15 text-good border-transparent"><GitMerge />Merged</Badge>
				<span class="text-muted-foreground">{r.merged_by} merged {plural(r.commits.length, 'commit')} from {r.mine ? 'you' : r.author} into <code class="text-foreground">{r.base}</code> {ago(r.merged_at).toLowerCase()}</span>
			{:else if r.state === 'closed'}
				<Badge variant="outline"><CircleX />Closed</Badge>
				<span class="text-muted-foreground">{r.mine ? 'Your' : `${r.author}'s`} work, not merged</span>
			{:else}
				<Badge variant="secondary">Open</Badge>
				<span class="text-muted-foreground">{r.mine ? 'You want' : `${r.author} wants`} to merge {plural(r.commits.length, 'commit')} into <code class="text-foreground">{r.base}</code></span>
			{/if}
		</div>

		<Tabs.Root bind:value={tab}>
			<Tabs.List variant="line" class="max-md:-mx-1">
				<Tabs.Trigger value="conversation" class="px-2">Conversation</Tabs.Trigger>
				<Tabs.Trigger value="commits" class="px-2">Commits <span class="text-muted-foreground tabular-nums">{r.commits.length}</span></Tabs.Trigger>
				<Tabs.Trigger value="files" class="px-2">Files <span class="text-muted-foreground tabular-nums">{r.files.length}</span></Tabs.Trigger>
			</Tabs.List>

			<Tabs.Content value="conversation" class="mt-4 flex max-w-3xl flex-col gap-5">
				{#if r.body}
					<div class="rounded-lg border px-4 py-3 max-md:-mx-4 max-md:rounded-none max-md:border-x-0">
						<p class="text-muted-foreground mb-1 text-xs">{r.mine ? 'You' : r.author} wrote</p>
						<p class="text-sm whitespace-pre-wrap">{r.body}</p>
					</div>
				{/if}

				<ol class="flex flex-col gap-3">
					{#each timeline as e (e.id)}
						<li class="flex gap-3 text-sm">
							<span class={cn('bg-muted mt-0.5 grid size-6 shrink-0 place-items-center rounded-full', tone(e.kind))}><e.Icon class="size-3.5" /></span>
							<div class="min-w-0 flex-1">
								<p><span class="font-medium">{e.user}</span> <span class="text-muted-foreground">{e.kind === 'merged' ? `merged it into ${r.base}` : verbs[e.kind]} · {ago(e.at).toLowerCase()}</span></p>
								{#if e.text}<p class="mt-1 whitespace-pre-wrap">{e.text}</p>{/if}
							</div>
						</li>
					{/each}
				</ol>

				{#if r.state === 'open' && r.merge}
					<div class="flex flex-col gap-3 rounded-lg border px-4 py-3 max-md:-mx-4 max-md:rounded-none max-md:border-x-0">
						{#if r.has_checks || r.checks}
							<div class="flex flex-wrap items-center gap-x-3 gap-y-1 text-sm">
								<p class="flex items-start gap-2">
									{#if !chk}
										<CircleDashed class="text-muted-foreground mt-0.5 size-4 shrink-0" /> Checks haven't run yet.
									{:else if chk.state === 'running'}
										<LoaderCircle class="text-muted-foreground mt-0.5 size-4 shrink-0 animate-spin" /> Checks running, started {ago(chk.started).toLowerCase()}…
									{:else if chk.state === 'passed'}
										<Check class="text-good mt-0.5 size-4 shrink-0" /> Checks passed in {duration(chk.seconds)}.
									{:else if chk.state === 'failed'}
										<CircleX class="text-destructive mt-0.5 size-4 shrink-0" /> Checks failed{chk.exit_code != null && chk.exit_code >= 0 ? ` (exit code ${chk.exit_code})` : ''}.
									{:else}
										<TriangleAlert class="text-warn mt-0.5 size-4 shrink-0" /> Checks couldn't run.
									{/if}
									{#if chk?.old}<span class="text-muted-foreground">(for an earlier version)</span>{/if}
								</p>
								<div class="flex gap-1">
									{#if chk && chk.state !== 'running' && r.can.read_log}
										<Button variant="ghost" size="sm" onclick={showLog}><ScrollText />Log</Button>
									{/if}
									{#if r.can.run_checks && chk?.state !== 'running'}
										<Button variant="ghost" size="sm" disabled={busy === 'checks'} onclick={rerun}><RefreshCw />{chk ? 'Run again' : 'Run checks'}</Button>
									{/if}
								</div>
							</div>
						{/if}
						{#if r.merge.state === 'clean'}
							<p class="flex items-start gap-2 text-sm"><Check class="text-good mt-0.5 size-4 shrink-0" /> Merges cleanly into {r.base}.</p>
						{:else if r.merge.state === 'conflicts'}
							<div class="flex items-start gap-2 text-sm">
								<TriangleAlert class="text-warn mt-0.5 size-4 shrink-0" />
								<div>
									<p>It clashes with changes made to {r.base} since it was sent, in {r.merge.files.join(', ')}.</p>
									<p class="text-muted-foreground">{r.mine ? 'You get' : `${r.author} gets`} the latest from {r.base} in the editor ({'{c}'}ode menu), fix{r.mine ? '' : 'es'} the clashes and send{r.mine ? '' : 's'} again.</p>
								</div>
							</div>
						{:else if r.merge.state === 'already'}
							<p class="flex items-start gap-2 text-sm"><Check class="text-good mt-0.5 size-4 shrink-0" /> Everything in it is already in {r.base}. You can close it.</p>
						{:else}
							<p class="text-destructive text-sm">{'error' in r.merge ? r.merge.error : ''}</p>
						{/if}
						{#if r.can.merge && r.merge.state === 'clean'}
							<div><Button onclick={() => (confirming = true)}><GitMerge />Merge into {r.base}</Button></div>
						{:else if !r.can.merge && r.merge.state === 'clean'}
							<p class="text-muted-foreground text-sm">Someone who can merge takes it from here.</p>
						{/if}
					</div>
				{/if}

				{#if r.can.comment}
					<div class="flex flex-col gap-2">
						<Textarea bind:value={text} placeholder="Leave a comment" rows={3} class="min-h-20" maxlength={5000} />
						<div class="flex flex-wrap items-center gap-2">
							{#if r.can.close}
								<Button variant="ghost" class="text-muted-foreground" disabled={!!busy} onclick={() => act('close', 'Closed')}>Close review</Button>
							{:else if r.can.reopen}
								<Button variant="ghost" disabled={!!busy} onclick={() => act('reopen', 'Reopened')}>Reopen</Button>
							{/if}
							<div class="flex-1"></div>
							{#if r.can.approve}
								<Button variant="outline" disabled={!!busy || !text.trim()} onclick={() => act('changes', 'Asked for changes')}>Ask for changes</Button>
								<Button variant="outline" disabled={!!busy} onclick={() => act('approve', 'Approved')}><Check />Approve</Button>
							{/if}
							<Button disabled={!!busy || !text.trim()} onclick={() => act('comment', 'Comment added')}>Comment</Button>
						</div>
					</div>
				{/if}
			</Tabs.Content>

			<Tabs.Content value="commits" class="mt-4">
				{#if r.commits.length === 0}
					<p class="text-muted-foreground text-sm">No commits to show.</p>
				{:else}
					<ol class="divide-y rounded-lg border max-md:-mx-4 max-md:rounded-none max-md:border-x-0">
						{#each r.commits as c (c.sha)}
							<li class="flex items-center gap-3 px-4 py-2.5 text-sm">
								<div class="min-w-0 flex-1">
									<p class="truncate">{c.subject}</p>
									<p class="text-muted-foreground text-xs">{c.author} · {ago(c.at).toLowerCase()}</p>
								</div>
								<code class="text-muted-foreground shrink-0 text-xs">{c.sha.slice(0, 7)}</code>
							</li>
						{/each}
					</ol>
				{/if}
			</Tabs.Content>

			<Tabs.Content value="files" class="mt-4 flex flex-col gap-3">
				<p class="text-muted-foreground text-sm">
					{plural(r.files.length, 'file')} changed · <span class="text-good">+{added}</span> <span class="text-destructive">−{removed}</span>
				</p>
				{#if diffError}
					<p class="text-destructive text-sm">{diffError}</p>
				{:else if !diff}
					<div class="text-muted-foreground flex items-center gap-2 text-sm"><LoaderCircle class="size-4 animate-spin" /> Loading the changes…</div>
				{:else}
					<DiffView files={diff.files} cut={diff.cut} />
				{/if}
			</Tabs.Content>
		</Tabs.Root>
	{/if}
</div>

<Dialog.Root bind:open={logOpen}>
	<Dialog.Content class="sm:max-w-4xl">
		<Dialog.Header>
			<Dialog.Title>Checks log</Dialog.Title>
			<Dialog.Description>What the checks printed{r?.checks?.old ? ', for an earlier version' : ''}. Only the end of a long log is kept.</Dialog.Description>
		</Dialog.Header>
		{#if log === null}
			<div class="text-muted-foreground flex items-center gap-2 text-sm"><LoaderCircle class="size-4 animate-spin" /> Loading…</div>
		{:else}
			<pre class="bg-muted max-h-[60vh] min-w-0 overflow-auto rounded-md p-3 font-mono text-xs leading-5 whitespace-pre-wrap break-words">{log}</pre>
		{/if}
	</Dialog.Content>
</Dialog.Root>

<Dialog.Root bind:open={confirming}>
	<Dialog.Content>
		<Dialog.Header>
			<Dialog.Title>Merge #{r?.id} into {r?.base}?</Dialog.Title>
			<Dialog.Description>
				“{r?.title}” goes into {r?.base} and is pushed to GitHub ({r?.repo}) straight away.
			</Dialog.Description>
		</Dialog.Header>
		{#if checksBad}
			<p class="text-warn flex items-start gap-2 text-sm"><TriangleAlert class="mt-0.5 size-4 shrink-0" /> Its checks didn't pass. Merge anyway only if you know why.</p>
		{:else if r?.checks?.state === 'running'}
			<p class="text-muted-foreground text-sm">Its checks are still running.</p>
		{/if}
		<Dialog.Footer>
			<Button variant="outline" onclick={() => (confirming = false)}>Cancel</Button>
			<Button disabled={busy === 'merge'} onclick={() => act('merge', `Merged into ${r?.base} and pushed to GitHub`)}>
				{#if busy === 'merge'}<LoaderCircle class="animate-spin" />Merging…{:else}<GitMerge />Merge and push{/if}
			</Button>
		</Dialog.Footer>
	</Dialog.Content>
</Dialog.Root>
