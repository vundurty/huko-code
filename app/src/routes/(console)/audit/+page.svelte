<script lang="ts">
	import PageHeader from '#lib/components/PageHeader.svelte';
	import { api, type AuditEntry } from '#lib/api.ts';
	import * as Table from '#lib/components/ui/table/index.ts';

	let entries = $state<AuditEntry[]>([]);
	api<{ entries: AuditEntry[] }>('/audit').then((r) => (entries = r.entries));
	const when = (t: number) =>
		new Date(t * 1000).toLocaleString(undefined, { dateStyle: 'medium', timeStyle: 'short' });
</script>

<svelte:head><title>Audit log · huko {'{c}'}ode</title></svelte:head>

<PageHeader title="Audit log" description="Who did what on this server, newest first" />

<div class="md:p-6">
	<div class="md:rounded-lg md:border">
		<Table.Root>
			<Table.Header class="max-md:hidden">
				<Table.Row>
					<Table.Head class="w-48">When</Table.Head>
					<Table.Head class="w-40">Who</Table.Head>
					<Table.Head class="w-56">What</Table.Head>
					<Table.Head>Details</Table.Head>
				</Table.Row>
			</Table.Header>
			<Table.Body>
				{#each entries as e (e.id)}
					<Table.Row>
						<Table.Cell class="text-muted-foreground text-sm whitespace-nowrap max-md:hidden">{when(e.at)}</Table.Cell>
						<Table.Cell class="font-medium max-md:hidden">{e.actor ?? 'System'}</Table.Cell>
						<Table.Cell class="max-md:px-4 max-md:py-3 max-md:whitespace-normal">
							<span class="md:hidden"><span class="font-medium">{e.actor ?? 'System'}</span> ·{' '}</span>{e.action}
							<span class="text-muted-foreground block text-xs md:hidden">{when(e.at)}{e.detail ? ` · ${e.detail}` : ''}</span>
						</Table.Cell>
						<Table.Cell class="text-muted-foreground text-sm whitespace-normal max-md:hidden">{e.detail}</Table.Cell>
					</Table.Row>
				{/each}
			</Table.Body>
		</Table.Root>
	</div>
</div>
