<script lang="ts">
	// A project's GitHub link, its key, syncing, and removing it.
	import { goto } from '$app/navigation';
	import Copy from '@lucide/svelte/icons/copy';
	import RefreshCw from '@lucide/svelte/icons/refresh-cw';
	import { toast } from 'svelte-sonner';
	import { api, type ProjectDetail } from '#lib/api.ts';
	import * as Alert from '#lib/components/ui/alert/index.ts';
	import { Button } from '#lib/components/ui/button/index.ts';
	import * as Card from '#lib/components/ui/card/index.ts';
	import * as Dialog from '#lib/components/ui/dialog/index.ts';
	import { Input } from '#lib/components/ui/input/index.ts';
	import { Label } from '#lib/components/ui/label/index.ts';
	import { Textarea } from '#lib/components/ui/textarea/index.ts';
	import { ago } from '#lib/format.ts';

	let { project, onchange }: { project: ProjectDetail; onchange: () => void } = $props();
	let syncing = $state(false);
	let confirm = $state(false);

	// Checks: one command, run on every review in a clean copy of its commit.
	let command = $state('');
	let savingChecks = $state(false);
	$effect(() => {
		command = project.check_command ?? '';
	});
	const checksChanged = $derived(command.trim() !== (project.check_command ?? ''));
	async function saveChecks() {
		savingChecks = true;
		try {
			await api(`/projects/${project.id}/checks`, { method: 'PUT', body: { command } });
			toast.success(command.trim() ? 'Checks saved. They run on the next review sent.' : 'Checks turned off');
			onchange();
		} catch (e) {
			toast.error((e as Error).message);
		} finally {
			savingChecks = false;
		}
	}

	// Previews: the command that serves the project, and its port.
	let previewCommand = $state('');
	let previewPort = $state(3000);
	let savingPreview = $state(false);
	$effect(() => {
		previewCommand = project.preview_command ?? '';
		previewPort = project.preview_port ?? 3000;
	});
	const previewChanged = $derived(
		previewCommand.trim() !== (project.preview_command ?? '') || Number(previewPort) !== (project.preview_port ?? 3000),
	);
	async function savePreview() {
		savingPreview = true;
		try {
			await api(`/projects/${project.id}/preview`, { method: 'PUT', body: { command: previewCommand, port: Number(previewPort) } });
			toast.success(previewCommand.trim() ? 'Preview saved' : 'Previews turned off');
			onchange();
		} catch (e) {
			toast.error((e as Error).message);
		} finally {
			savingPreview = false;
		}
	}

	async function sync() {
		syncing = true;
		try {
			const r = await api<{ sync_error: string | null }>(`/projects/${project.id}/sync`, { method: 'POST' });
			if (r.sync_error) toast.error(r.sync_error);
			else toast.success('Up to date with GitHub');
			onchange();
		} finally {
			syncing = false;
		}
	}
	async function remove() {
		await api(`/projects/${project.id}`, { method: 'DELETE' });
		toast.success(`${project.name} removed from this server`);
		goto('/');
	}
</script>

<div class="grid max-w-3xl gap-4">
	<Card.Root>
		<Card.Header>
			<Card.Title>GitHub</Card.Title>
			<Card.Description>github.com/{project.repo} · branch <span class="font-mono">{project.branch}</span></Card.Description>
		</Card.Header>
		<Card.Content class="grid gap-3">
			<div class="flex flex-wrap items-center gap-3 text-sm">
				<span class="text-muted-foreground">Last synced {ago(project.synced).toLowerCase()}</span>
				<Button variant="outline" size="sm" onclick={sync} disabled={syncing}><RefreshCw class={syncing ? 'animate-spin' : ''} /> Sync now</Button>
			</div>
			{#if project.sync_error}
				<Alert.Root variant="destructive"><Alert.Description>{project.sync_error}</Alert.Description></Alert.Root>
			{/if}
			<div class="grid gap-1.5">
				<span class="text-muted-foreground text-xs font-medium">Deploy key (on GitHub under Settings → Deploy keys)</span>
				<div class="bg-muted flex min-w-0 items-center gap-2 rounded-md border p-2 ps-3">
					<code class="min-w-0 flex-1 truncate font-mono text-xs">{project.public_key}</code>
					<Button variant="outline" size="sm" onclick={() => navigator.clipboard.writeText(project.public_key).then(() => toast.success('Key copied'))}><Copy /> Copy</Button>
				</div>
			</div>
		</Card.Content>
	</Card.Root>

	<Card.Root>
		<Card.Header>
			<Card.Title>Checks</Card.Title>
			<Card.Description>
				Runs on every review, in a clean copy of its work. Packages install through the server's package proxy; nothing else is reachable and no keys are there. Up to 15 minutes. Leave it empty for no checks.
			</Card.Description>
		</Card.Header>
		<Card.Content class="grid gap-3">
			<Textarea bind:value={command} rows={2} class="font-mono text-[13px]" placeholder="npm ci && npm run build && npm test" maxlength={2000} aria-label="Check command" />
			<div>
				<Button size="sm" onclick={saveChecks} disabled={savingChecks || !checksChanged}>Save</Button>
			</div>
		</Card.Content>
	</Card.Root>

	<Card.Root>
		<Card.Header>
			<Card.Title>Preview</Card.Title>
			<Card.Description>
				Runs the project so people can try work in their browser, from Preview in VS Code or on a review. It runs the whole project, hidden folders included, so a member's code can show hidden files in their own preview. Only the package proxy is reachable, and no keys are there. Leave it empty for no previews.
			</Card.Description>
		</Card.Header>
		<Card.Content class="grid gap-3">
			<Textarea bind:value={previewCommand} rows={2} class="font-mono text-[13px]" placeholder="npm ci && npm run dev -- --host 0.0.0.0 --port 3000" maxlength={2000} aria-label="Preview command" />
			<div class="flex flex-wrap items-end gap-3">
				<div class="grid gap-1.5">
					<Label for="pport" class="text-muted-foreground text-xs">Port it serves on</Label>
					<Input id="pport" type="number" min={1024} max={65535} bind:value={previewPort} class="w-28 font-mono" />
				</div>
				<Button size="sm" onclick={savePreview} disabled={savingPreview || !previewChanged}>Save</Button>
			</div>
			<p class="text-muted-foreground text-xs">The command gets <code class="font-mono">PORT</code> and <code class="font-mono">HOST=0.0.0.0</code>. It must listen on that port on all addresses.</p>
		</Card.Content>
	</Card.Root>

	<Card.Root class="border-destructive/40">
		<Card.Header>
			<Card.Title>Remove from this server</Card.Title>
			<Card.Description>Deletes the server's copy, its key and its folder rules. The repository on GitHub isn't touched.</Card.Description>
		</Card.Header>
		<Card.Content>
			<Button variant="destructive" onclick={() => (confirm = true)}>Remove project</Button>
		</Card.Content>
	</Card.Root>
</div>

<Dialog.Root bind:open={confirm}>
	<Dialog.Content>
		<Dialog.Header>
			<Dialog.Title>Remove {project.name}?</Dialog.Title>
			<Dialog.Description>Everyone loses access to it here. You can add it again from GitHub later, but its folder rules will be gone.</Dialog.Description>
		</Dialog.Header>
		<Dialog.Footer>
			<Button variant="outline" onclick={() => (confirm = false)}>Cancel</Button>
			<Button variant="destructive" onclick={remove}>Remove</Button>
		</Dialog.Footer>
	</Dialog.Content>
</Dialog.Root>
