<script lang="ts">
	// Spend on AI, per calendar month (UTC), from the usage each provider
	// reported. The owner sees everyone; members see their own.
	import ChevronLeft from '@lucide/svelte/icons/chevron-left';
	import ChevronRight from '@lucide/svelte/icons/chevron-right';
	import TriangleAlert from '@lucide/svelte/icons/triangle-alert';
	import PageHeader from '#lib/components/PageHeader.svelte';
	import { api, type Spend } from '#lib/api.ts';
	import { Button } from '#lib/components/ui/button/index.ts';
	import * as Table from '#lib/components/ui/table/index.ts';
	import { cents, money, tokens } from '#lib/format.ts';
	import { session } from '#lib/session.svelte.ts';

	let data = $state<Spend | null>(null);
	let error = $state('');
	let at = $state<number | undefined>(undefined);
	$effect(() => {
		const q = at ? `?at=${at}` : '';
		api<Spend>(`/spend${q}`)
			.then((d) => (data = d))
			.catch((e) => (error = e.message));
	});
	const owner = $derived(session.me?.owner ?? false);
	const thisMonth = $derived(data ? data.end > Date.now() / 1000 : true);
	const monthName = $derived(
		data ? new Date(data.start * 1000).toLocaleDateString(undefined, { month: 'long', year: 'numeric', timeZone: 'UTC' }) : '',
	);

	// The daily chart: one series, bars from a zero baseline.
	const peak = $derived(Math.max(1, ...(data?.days.map((d) => d.spent) ?? [1])));
	const today = new Date().toISOString().slice(0, 10);
	let hover = $state<number | null>(null);
	let asTable = $state(false);
	const dayName = (d: string) => new Date(`${d}T00:00:00Z`).toLocaleDateString(undefined, { day: 'numeric', month: 'short', timeZone: 'UTC' });
	const used = (spent: number, budget: number | null) => (budget == null || budget <= 0 ? null : spent / (budget * 10_000));
	const hovered = $derived(hover !== null && data ? data.days[hover] : null);
	const people = $derived((data?.people ?? []).map((p) => ({ ...p, u: used(p.spent, p.budget_cents) })));
</script>

<svelte:head><title>Spend · huko {'{c}'}ode</title></svelte:head>

<PageHeader title="Spend" description={owner ? 'AI spend on this server, from what each provider reported' : 'Your AI spend, from what each provider reported'}>
	{#snippet actions()}
		{#if data}
			<div class="flex items-center gap-1">
				<Button variant="ghost" size="icon-sm" aria-label="Month before" onclick={() => (at = data!.start - 1)}><ChevronLeft /></Button>
				<span class="min-w-28 text-center text-sm font-medium">{monthName}</span>
				<Button variant="ghost" size="icon-sm" aria-label="Month after" disabled={thisMonth} onclick={() => (at = data!.end)}><ChevronRight /></Button>
			</div>
		{/if}
	{/snippet}
</PageHeader>

<div class="grid gap-8 p-4 md:p-6">
	{#if error}
		<p class="text-destructive text-sm">{error}</p>
	{:else if data}
		<section class="grid gap-1">
			<span class="text-muted-foreground text-sm">{owner ? 'Spent in' : 'You spent in'} {monthName}</span>
			<span class="font-heading text-4xl tabular-nums">{money(data.total)}</span>
		</section>

		{#if data.unpriced.length}
			<p class="text-warn flex items-start gap-2 text-sm">
				<TriangleAlert class="mt-0.5 size-4 shrink-0" />
				<span>
					{data.unpriced.length === 1 ? 'One model has' : `${data.unpriced.length} models have`} no price, so {data.unpriced.length === 1 ? 'its' : 'their'} calls count as $0:
					<span class="font-mono text-[13px]">{data.unpriced.join(', ')}</span>.
					{#if owner}<a href="/keys" class="underline underline-offset-4">Set prices</a>{/if}
				</span>
			</p>
		{/if}

		<section class="grid gap-3">
			<div class="flex items-baseline justify-between gap-3">
				<h2 class="text-base">By day</h2>
				<button type="button" class="text-link text-sm underline-offset-4 hover:underline" onclick={() => (asTable = !asTable)}>{asTable ? 'Show the chart' : 'Show as a table'}</button>
			</div>
			{#if asTable}
				<div class="max-h-80 overflow-y-auto rounded-lg border">
					<Table.Root>
						<Table.Header><Table.Row><Table.Head class="ps-4">Day</Table.Head><Table.Head class="pe-4 text-end">Spent</Table.Head></Table.Row></Table.Header>
						<Table.Body>
							{#each data.days.filter((d) => d.day <= today) as d (d.day)}
								<Table.Row><Table.Cell class="ps-4">{dayName(d.day)}</Table.Cell><Table.Cell class="pe-4 text-end tabular-nums">{money(d.spent)}</Table.Cell></Table.Row>
							{/each}
						</Table.Body>
					</Table.Root>
				</div>
			{:else}
				<div class="relative">
					<div class="flex h-40 items-end gap-[2px] border-b" role="img" aria-label="Spend per day in {monthName}; peak {money(peak)}">
						{#each data.days as d, i (d.day)}
							<!-- svelte-ignore a11y_no_static_element_interactions -->
							<div class="flex h-full flex-1 items-end" onmouseenter={() => (hover = i)} onmouseleave={() => (hover = null)}>
								<div
									class="w-full rounded-t-[4px] {d.spent > 0 ? 'bg-chart' : ''} {hover === i ? 'opacity-80' : ''}"
									style="height:{d.spent > 0 ? Math.max(3, (d.spent / peak) * 100) : 0}%"
								></div>
							</div>
						{/each}
					</div>
					{#if hover !== null && hovered}
						<div
							class="bg-popover text-popover-foreground pointer-events-none absolute -top-2 z-10 -translate-x-1/2 -translate-y-full rounded-md border px-2.5 py-1.5 text-xs whitespace-nowrap shadow-sm"
							style="left:{((hover + 0.5) / data.days.length) * 100}%"
						>
							<span class="text-muted-foreground">{dayName(hovered.day)}</span> <span class="font-medium tabular-nums">{money(hovered.spent)}</span>
						</div>
					{/if}
					<div class="text-muted-foreground mt-1 flex justify-between text-xs">
						<span>{dayName(data.days[0].day)}</span>
						<span>peak {money(peak === 1 ? 0 : peak)}</span>
						<span>{dayName(data.days[data.days.length - 1].day)}</span>
					</div>
				</div>
			{/if}
		</section>

		{#if owner}
			<section class="grid gap-3">
				<h2 class="text-base">By person</h2>
				{#if data.people.length}
					<div class="rounded-lg border max-md:-mx-4 max-md:rounded-none max-md:border-x-0">
						<Table.Root>
							<Table.Header class="max-md:hidden">
								<Table.Row>
									<Table.Head class="ps-4">Person</Table.Head>
									<Table.Head class="w-[40%]">Team keys, of their budget</Table.Head>
									<Table.Head class="text-end">Own keys</Table.Head>
									<Table.Head class="pe-4 text-end">Calls</Table.Head>
								</Table.Row>
							</Table.Header>
							<Table.Body>
								{#each people as p (p.user_id ?? p.name)}
									<Table.Row>
										<Table.Cell class="ps-4 font-medium max-md:py-3">
											{p.name}
											<span class="text-muted-foreground block text-xs font-normal md:hidden">
												{money(p.spent)}{p.budget_cents != null ? ` of ${cents(p.budget_cents)}` : ''}{p.own_spent ? ` · own keys ${money(p.own_spent)}` : ''}
											</span>
										</Table.Cell>
										<Table.Cell class="max-md:hidden">
											<div class="flex items-center gap-3">
												<span class="w-28 shrink-0 text-sm tabular-nums">{money(p.spent)}{p.budget_cents != null ? ` / ${cents(p.budget_cents)}` : ''}</span>
												{#if p.u != null}
													<div class="bg-muted h-1.5 flex-1 overflow-hidden rounded-full" role="meter" aria-valuenow={Math.round(p.u * 100)} aria-valuemin={0} aria-valuemax={100} aria-label="Budget used">
														<div class="h-full rounded-full {p.u >= 1 ? 'bg-destructive' : 'bg-chart'}" style="width:{Math.min(100, p.u * 100)}%"></div>
													</div>
													<span class="text-muted-foreground w-16 text-end text-xs">{p.u >= 1 ? 'used up' : `${Math.round(p.u * 100)}%`}</span>
												{:else}
													<span class="text-muted-foreground text-xs">no limit</span>
												{/if}
											</div>
										</Table.Cell>
										<Table.Cell class="text-muted-foreground text-end text-sm tabular-nums max-md:hidden">{p.own_spent ? money(p.own_spent) : '—'}</Table.Cell>
										<Table.Cell class="text-muted-foreground pe-4 text-end text-sm tabular-nums max-md:hidden">{p.calls}</Table.Cell>
									</Table.Row>
								{/each}
							</Table.Body>
						</Table.Root>
					</div>
				{:else}
					<p class="text-muted-foreground text-sm">Nobody has used AI this month yet.</p>
				{/if}
			</section>
		{/if}

		<section class="grid gap-3">
			<h2 class="text-base">By model</h2>
			{#if data.models.length}
				<div class="rounded-lg border max-md:-mx-4 max-md:rounded-none max-md:border-x-0">
					<Table.Root>
						<Table.Header class="max-md:hidden">
							<Table.Row>
								<Table.Head class="ps-4">Model</Table.Head>
								<Table.Head class="text-end">Spent</Table.Head>
								<Table.Head class="text-end">Calls</Table.Head>
								<Table.Head class="text-end">Tokens in</Table.Head>
								<Table.Head class="pe-4 text-end">Tokens out</Table.Head>
							</Table.Row>
						</Table.Header>
						<Table.Body>
							{#each data.models as m (m.model)}
								<Table.Row>
									<Table.Cell class="ps-4 max-md:py-3">
										<span class="font-mono text-[13px]">{m.model}</span>
										<span class="text-muted-foreground block text-xs md:hidden">{money(m.spent)} · {m.calls} calls</span>
									</Table.Cell>
									<Table.Cell class="text-end text-sm tabular-nums max-md:hidden">{money(m.spent)}</Table.Cell>
									<Table.Cell class="text-muted-foreground text-end text-sm tabular-nums max-md:hidden">{m.calls}</Table.Cell>
									<Table.Cell class="text-muted-foreground text-end text-sm tabular-nums max-md:hidden">{tokens(m.input)}</Table.Cell>
									<Table.Cell class="text-muted-foreground pe-4 text-end text-sm tabular-nums max-md:hidden">{tokens(m.output)}</Table.Cell>
								</Table.Row>
							{/each}
						</Table.Body>
					</Table.Root>
				</div>
			{:else}
				<p class="text-muted-foreground text-sm">No AI calls in {monthName}.</p>
			{/if}
		</section>
	{/if}
</div>
