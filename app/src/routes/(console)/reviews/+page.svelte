<script lang="ts">
	// Work sent for review on the projects I can see: open first, then merged
	// and closed ones.
	import { goto } from '$app/navigation';
	import { page } from '$app/state';
	import GitPullRequest from '@lucide/svelte/icons/git-pull-request';
	import MessageSquare from '@lucide/svelte/icons/message-square';
	import PageHeader from '#lib/components/PageHeader.svelte';
	import { Badge } from '#lib/components/ui/badge/index.ts';
	import * as Tabs from '#lib/components/ui/tabs/index.ts';
	import { api, type ReviewState, type Reviews } from '#lib/api.ts';
	import { ago } from '#lib/format.ts';

	const STATES: { value: ReviewState; label: string }[] = [
		{ value: 'open', label: 'Open' },
		{ value: 'merged', label: 'Merged' },
		{ value: 'closed', label: 'Closed' },
	];
	const current = $derived((page.url.searchParams.get('state') as ReviewState | null) ?? 'open');

	let data = $state<Reviews | null>(null);
	let error = $state('');
	$effect(() => {
		const s = current;
		let gone = false;
		api<Reviews>(`/reviews?state=${s}`)
			.then((d) => !gone && (data = d))
			.catch((e) => !gone && (error = e.message));
		return () => (gone = true);
	});

	function pick(v: string) {
		goto(v === 'open' ? '/reviews' : `/reviews?state=${v}`, { replaceState: true });
	}
</script>

<svelte:head><title>Reviews · huko {'{c}'}ode</title></svelte:head>

<PageHeader title="Reviews" description="Work sent from the editor, waiting for a look and a merge" />

<div class="flex flex-col gap-4 p-4 md:p-6">
	<Tabs.Root value={current} onValueChange={pick}>
		<Tabs.List>
			{#each STATES as s (s.value)}
				<Tabs.Trigger value={s.value} class="px-3">
					{s.label}
					{#if data}<span class="text-muted-foreground tabular-nums">{data.counts[s.value]}</span>{/if}
				</Tabs.Trigger>
			{/each}
		</Tabs.List>
	</Tabs.Root>

	{#if error}
		<p class="text-destructive text-sm">{error}</p>
	{:else if data && data.reviews.length === 0}
		<div class="flex flex-col items-center gap-3 rounded-lg border border-dashed px-6 py-16 text-center">
			<GitPullRequest class="text-muted-foreground size-8" />
			<h2 class="text-lg">{current === 'open' ? 'Nothing waiting' : `No ${current} reviews`}</h2>
			<p class="text-muted-foreground max-w-sm text-sm">
				{current === 'open'
					? 'When someone presses Send for review above their editor, their work shows up here.'
					: 'They show up here once there are some.'}
			</p>
		</div>
	{:else if data}
		<ul class="divide-y rounded-lg border max-md:-mx-4 max-md:rounded-none max-md:border-x-0">
			{#each data.reviews as r (r.id)}
				<li>
					<a href="/reviews/{r.id}" class="hover:bg-muted/50 flex items-center gap-3 px-4 py-3">
						<div class="min-w-0 flex-1">
							<p class="truncate font-medium">{r.title}</p>
							<p class="text-muted-foreground truncate text-xs">
								#{r.id} · {r.project} · {r.mine ? 'You' : r.author} · {current === 'open' ? `sent ${ago(r.created).toLowerCase()}` : ago(r.updated)}
							</p>
						</div>
						{#if r.comments > 0}
							<span class="text-muted-foreground flex shrink-0 items-center gap-1 text-xs tabular-nums" title="{r.comments} comments">
								<MessageSquare class="size-3.5" />{r.comments}
							</span>
						{/if}
						<span class="shrink-0">
							{#if r.state === 'merged'}
								<Badge class="bg-good/15 text-good border-transparent">Merged</Badge>
							{:else if r.state === 'closed'}
								<Badge variant="outline">Closed</Badge>
							{:else if r.verdict === 'approved'}
								<Badge class="bg-good/15 text-good border-transparent">Approved</Badge>
							{:else if r.verdict === 'changes'}
								<Badge class="bg-warn/15 text-warn border-transparent">Changes asked</Badge>
							{:else}
								<Badge variant="secondary">Waiting</Badge>
							{/if}
						</span>
					</a>
				</li>
			{/each}
		</ul>
	{/if}
</div>
