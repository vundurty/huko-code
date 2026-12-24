<script lang="ts">
	import TriangleAlert from '@lucide/svelte/icons/triangle-alert';
	// Who sees which folders on one project. Pick a person or a role, set each
	// folder to Hidden, Read or Edit, and see what their workspace will hold
	// before saving. Subfolders follow their parent until given a rule.
	import ChevronRight from '@lucide/svelte/icons/chevron-right';
	import Folder from '@lucide/svelte/icons/folder';
	import FileText from '@lucide/svelte/icons/file-text';
	import Undo2 from '@lucide/svelte/icons/undo-2';
	import { toast } from 'svelte-sonner';
	import LevelPicker from '#lib/components/LevelPicker.svelte';
	import { api, type Access, type Level, type Member, type Role } from '#lib/api.ts';
	import * as Alert from '#lib/components/ui/alert/index.ts';
	import { Badge } from '#lib/components/ui/badge/index.ts';
	import { Button } from '#lib/components/ui/button/index.ts';
	import * as Select from '#lib/components/ui/select/index.ts';
	import { depth, leaf, parent, resolve } from '#lib/rules.ts';
	import { cn } from '#lib/utils.ts';

	let { projectId, members, roles }: { projectId: number; members: Member[]; roles: Role[] } = $props();

	const subjects = $derived([
		...members.map((m) => ({ value: `user:${m.id}`, label: `${m.name} (${m.role})`, group: 'People' })),
		...roles.map((r) => ({ value: `role:${r.id}`, label: `Everyone with ${r.name}`, group: 'Roles' })),
	]);
	let subject = $state('');
	$effect(() => {
		if (!subject && subjects.length) subject = subjects[0].value;
	});

	let access = $state<Access | null>(null);
	let rules = $state<Record<string, Level>>({});
	let saved = $state('{}');
	let open = $state<Set<string>>(new Set());
	let busy = $state(false);
	let error = $state('');

	$effect(() => {
		if (!subject) return;
		const s = subject;
		error = '';
		api<Access>(`/projects/${projectId}/access?subject=${encodeURIComponent(s)}`)
			.then((a) => {
				if (s !== subject) return;
				access = a;
				rules = { ...a.rules };
				saved = JSON.stringify(sorted(a.rules));
			})
			.catch((e) => (error = e.message));
	});

	const sorted = (r: Record<string, Level>) => Object.fromEntries(Object.entries(r).sort(([a], [b]) => a.localeCompare(b)));
	const dirty = $derived(JSON.stringify(sorted(rules)) !== saved);
	const isUser = $derived(subject.startsWith('user:'));
	const person = $derived(isUser ? rules : {});
	const roleRules = $derived(isUser ? (access?.role_rules ?? {}) : rules);

	const folders = $derived((access?.folders ?? []).map((f) => f.path).filter((p) => p !== '/'));
	const hasKids = $derived(new Set(folders.map(parent).filter(Boolean)));
	const visibleRows = $derived(
		folders.filter((p) => {
			let up = parent(p);
			while (up) {
				if (!open.has(up)) return false;
				up = parent(up);
			}
			return true;
		}),
	);

	function levelOf(p: string) {
		return resolve(p, person, roleRules, access?.default ?? 'Hidden');
	}
	function note(p: string) {
		const r = levelOf(p);
		if (rules[p]) return '';
		if (r.from === 'default') return `${access?.default} by default`;
		if (r.from === 'role' && isUser && r.at === p) return 'set by their role';
		return `follows ${r.at}${r.from === 'role' && isUser ? ' (role)' : ''}`;
	}
	function pick(p: string, l: Level) {
		rules = { ...rules, [p]: l };
	}
	function clear(p: string) {
		const { [p]: _, ...rest } = rules;
		rules = rest;
	}
	function toggle(p: string) {
		const next = new Set(open);
		if (next.has(p)) next.delete(p);
		else next.add(p);
		open = next;
	}

	// The workspace summary: each visible folder whose parent is hidden or at a different level.
	const summary = $derived.by(() => {
		if (!access) return [];
		const out: { path: string; level: Level }[] = [];
		if (levelOf('/').level !== 'Hidden') out.push({ path: 'Top-level files', level: levelOf('/').level });
		for (const p of folders) {
			const l = levelOf(p).level;
			if (l === 'Hidden') continue;
			const up = parent(p);
			if (up && levelOf(up).level === l) continue;
			out.push({ path: p, level: l });
		}
		return out;
	});

	async function save() {
		busy = true;
		try {
			await api(`/projects/${projectId}/access`, { method: 'PUT', body: { subject, rules } });
			saved = JSON.stringify(sorted(rules));
			toast.success('Folder access saved');
		} catch (e) {
			toast.error((e as Error).message);
		} finally {
			busy = false;
		}
	}

	const tone: Record<Level, string> = {
		Hidden: 'border-destructive/30 text-destructive',
		Read: 'border-sky-500/40 text-sky-700 dark:text-sky-300',
		Edit: 'border-primary/60 text-lime-800 dark:text-primary',
	};
	const subjectLabel = $derived(subjects.find((s) => s.value === subject)?.label ?? 'Pick a person or role');
</script>

<div class="grid gap-4">
	<div class="flex flex-wrap items-end gap-3">
		<div class="grid gap-1.5">
			<span class="text-muted-foreground text-xs font-medium">Rules for</span>
			<Select.Root type="single" bind:value={subject}>
				<Select.Trigger class="w-80 max-w-full">{subjectLabel}</Select.Trigger>
				<Select.Content>
					{#if members.length}
						<Select.Group>
							<Select.GroupHeading>People on this project</Select.GroupHeading>
							{#each subjects.filter((s) => s.group === 'People') as s (s.value)}
								<Select.Item value={s.value} label={s.label}>{s.label}</Select.Item>
							{/each}
						</Select.Group>
						<Select.Separator />
					{/if}
					<Select.Group>
						<Select.GroupHeading>Roles</Select.GroupHeading>
						{#each subjects.filter((s) => s.group === 'Roles') as s (s.value)}
							<Select.Item value={s.value} label={s.label}>{s.label}</Select.Item>
						{/each}
					</Select.Group>
				</Select.Content>
			</Select.Root>
		</div>
		<div class="ms-auto flex gap-2">
			<Button variant="outline" disabled={!dirty || busy} onclick={() => (rules = JSON.parse(saved))}>Discard</Button>
			<Button disabled={!dirty || busy || access?.see_all} onclick={save}>{busy ? 'Saving…' : 'Save rules'}</Button>
		</div>
	</div>

	{#if error}
		<Alert.Root variant="destructive"><Alert.Description>{error}</Alert.Description></Alert.Root>
	{/if}

	{#if access && !access.see_all && !access.chat_only && summary.length === 0}
		<Alert.Root class="border-warn/40">
			<TriangleAlert class="text-warn" />
			<Alert.Title>{isUser ? `${subjectLabel.replace(/ \(.*\)$/, '')} can't see any folders yet` : "Nobody with this role can see any folders yet"}</Alert.Title>
			<Alert.Description>Their workspace opens empty. Set the folders they work on to Read or Edit, then save.</Alert.Description>
		</Alert.Root>
	{/if}

	{#if access?.see_all}
		<Alert.Root>
			<Alert.Title>This role sees the whole project</Alert.Title>
			<Alert.Description>Maintainers (and roles with "Sees the whole project" on) get every folder. Folder rules don't apply to them.</Alert.Description>
		</Alert.Root>
	{:else if access?.chat_only}
		<Alert.Root>
			<Alert.Title>Chat-only: they never see code</Alert.Title>
			<Alert.Description>These rules will set which folders their AI may change when chat-only work arrives. They see no files either way.</Alert.Description>
		</Alert.Root>
	{/if}

	{#if access}
		<div class="grid gap-4 xl:grid-cols-[minmax(0,1fr)_300px]">
			<div class="overflow-hidden rounded-lg border">
				<div class="bg-muted/50 text-muted-foreground flex items-center gap-3 border-b px-3 py-2 text-xs">
					<span class="flex-1">Folders on the main branch</span>
					<span class="hidden sm:inline">Subfolders follow their parent unless set</span>
				</div>
				<ul class="divide-y text-sm">
					<li class="flex min-h-11 items-center gap-2 px-3 py-1.5">
						<span class="w-5"></span>
						<FileText class="text-muted-foreground size-4" />
						<span class="min-w-0 flex-1 truncate">
							<span class="max-sm:hidden">Top-level files</span><span class="sm:hidden">Top files</span>
							<span class="text-muted-foreground ms-1 hidden text-xs sm:inline">{access.files.slice(0, 4).join(', ')}{access.files.length > 4 ? '…' : ''}</span>
						</span>
						{@render own('/')}
						<LevelPicker level={levelOf('/').level} own={!!rules['/']} label="Access to top-level files" disabled={access.see_all} onpick={(l) => pick('/', l)} />
					</li>
					{#each visibleRows as p (p)}
						<li class="flex min-h-11 items-center gap-2 py-1.5 pe-3" style="padding-inline-start: {12 + depth(p) * 20}px">
							{#if hasKids.has(p)}
								<button type="button" class="text-muted-foreground hover:text-foreground grid size-5 place-items-center rounded" aria-label="{open.has(p) ? 'Collapse' : 'Expand'} {p}" aria-expanded={open.has(p)} onclick={() => toggle(p)}>
									<ChevronRight class={cn('size-4 transition-transform', open.has(p) && 'rotate-90')} />
								</button>
							{:else}
								<span class="w-5"></span>
							{/if}
							<Folder class={cn('size-4', levelOf(p).level === 'Hidden' ? 'text-muted-foreground/50' : 'text-muted-foreground')} />
							<span class={cn('min-w-0 flex-1 truncate font-mono text-[13px]', levelOf(p).level === 'Hidden' && 'text-muted-foreground')}>
								{leaf(p)}
								{#if note(p)}<span class="text-muted-foreground ms-2 hidden font-sans text-xs sm:inline">{note(p)}</span>{/if}
							</span>
							{@render own(p)}
							<LevelPicker level={levelOf(p).level} own={!!rules[p]} label="Access to {p}" disabled={access.see_all} onpick={(l) => pick(p, l)} />
						</li>
					{/each}
					{#if folders.length === 0}
						<li class="text-muted-foreground px-3 py-6 text-center text-sm">No folders on this branch.</li>
					{/if}
				</ul>
			</div>

			<aside class="grid content-start gap-3">
				<div class="rounded-lg border p-4">
					<h3 class="text-base">Their workspace will contain</h3>
					{#if access.see_all}
						<p class="text-muted-foreground mt-2 text-sm">Everything.</p>
					{:else if summary.length === 0}
						<p class="text-muted-foreground mt-2 text-sm">Nothing yet. Every folder is hidden.</p>
					{:else}
						<ul class="mt-3 grid gap-1.5">
							{#each summary as s (s.path)}
								<li class="flex items-center gap-2 text-sm">
									<span class="min-w-0 flex-1 truncate font-mono text-[13px]">{s.path}</span>
									<Badge variant="outline" class={tone[s.level]}>{s.level}</Badge>
								</li>
							{/each}
						</ul>
					{/if}
				</div>
				<p class="text-muted-foreground text-xs leading-relaxed max-md:hidden">
					Hidden folders aren't in their workspace at all, so their AI agent can't read them either. Changes outside Edit folders are refused when they send work for review. Previews still run the whole app.
				</p>
			</aside>
		</div>
	{/if}
</div>

{#snippet own(p: string)}
	{#if rules[p]}
		<Button variant="ghost" size="icon-sm" aria-label="Clear the rule on {p === '/' ? 'top-level files' : p}" title="Follow the parent again" onclick={() => clear(p)}>
			<Undo2 />
		</Button>
	{:else}
		<span class="size-7"></span>
	{/if}
{/snippet}
