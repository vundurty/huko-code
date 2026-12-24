<script lang="ts">
	// What this is, who made it, and its licence. The credit below must stay
	// in every copy and every changed version (ADDITIONAL-TERMS.md, term 1).
	import ExternalLink from '@lucide/svelte/icons/external-link';
	import PageHeader from '#lib/components/PageHeader.svelte';
	import Wordmark from '#lib/components/Wordmark.svelte';
	import * as Card from '#lib/components/ui/card/index.ts';
	import { api, type State } from '#lib/api.ts';

	let info = $state<State | null>(null);
	api<State>('/state').then((s) => (info = s));
</script>

<svelte:head><title>About · huko {'{c}'}ode</title></svelte:head>

<PageHeader title="About" description="What this is and who made it" />

<div class="grid max-w-3xl gap-4 p-4 md:p-6">
	<Card.Root>
		<Card.Header>
			<Card.Title class="text-xl">huko <Wordmark /></Card.Title>
			<Card.Description>A coding tool for teams, on your own server. Free, for the community.</Card.Description>
		</Card.Header>
		<Card.Content class="grid gap-3 text-sm">
			<p class="font-medium" data-credit>Based on huko {'{c}'}ode by Sudeep Vundurty</p>
			<p class="text-muted-foreground">huko {'{c}'}ode is a brand of Shepherd Games, India.</p>
			<p class="text-muted-foreground">
				Free software under the GNU Affero General Public License, version 3, with two added terms: keep this credit, and changed versions use their own name.
			</p>
			<div class="flex flex-wrap gap-x-4 gap-y-1">
				{#if info?.source}
					<a class="text-link inline-flex items-center gap-1 hover:underline" href={info.source} target="_blank" rel="noreferrer">Source code <ExternalLink class="size-3.5" /></a>
				{/if}
				<a class="text-link inline-flex items-center gap-1 hover:underline" href="https://www.gnu.org/licenses/agpl-3.0.html" target="_blank" rel="noreferrer">The licence <ExternalLink class="size-3.5" /></a>
			</div>
			{#if info?.version}<p class="text-muted-foreground text-xs">Version {info.version}</p>{/if}
		</Card.Content>
	</Card.Root>
</div>
