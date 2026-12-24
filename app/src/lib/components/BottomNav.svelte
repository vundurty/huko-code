<script lang="ts">
	// Phones only: the console's pages as icon tabs along the bottom, with the
	// rest (audit log, account, log out) in a menu that slides up above them.
	import Info from '@lucide/svelte/icons/info';
	import { goto } from '$app/navigation';
	import { page } from '$app/state';
	import FolderGit2 from '@lucide/svelte/icons/folder-git-2';
	import GitPullRequest from '@lucide/svelte/icons/git-pull-request';
	import Users from '@lucide/svelte/icons/users';
	import SquareTerminal from '@lucide/svelte/icons/square-terminal';
	import ShieldCheck from '@lucide/svelte/icons/shield-check';
	import ScrollText from '@lucide/svelte/icons/scroll-text';
	import DatabaseBackup from '@lucide/svelte/icons/database-backup';
	import KeyRound from '@lucide/svelte/icons/key-round';
	import ChartColumn from '@lucide/svelte/icons/chart-column';
	import Menu from '@lucide/svelte/icons/menu';
	import LogOut from '@lucide/svelte/icons/log-out';
	import UserRound from '@lucide/svelte/icons/user-round';
	import * as Avatar from '#lib/components/ui/avatar/index.ts';
	import * as Sheet from '#lib/components/ui/sheet/index.ts';
	import { initials } from '#lib/format.ts';
	import { logout, session } from '#lib/session.svelte.ts';
	import { cn } from '#lib/utils.ts';

	const tabs = $derived([
		{ href: '/', label: 'Projects', icon: FolderGit2, show: true },
		{ href: '/reviews', label: 'Reviews', icon: GitPullRequest, show: true },
		{ href: '/workspaces', label: 'Workspaces', icon: SquareTerminal, show: true },
		{ href: '/people', label: 'People', icon: Users, show: session.me?.owner },
	]);
	const path = $derived(page.url.pathname);
	const active = (href: string) => (href === '/' ? path === '/' || path.startsWith('/projects') : path.startsWith(href));
	const inMore = $derived(['/audit', '/account', '/keys', '/spend', '/roles', '/about'].some((p) => path.startsWith(p)));

	let more = $state(false);
	function go(href: string) {
		more = false;
		goto(href);
	}
	async function out() {
		more = false;
		await logout();
		goto('/login');
	}
	const tab = 'flex min-w-0 flex-1 flex-col items-center justify-center gap-0.5 text-[11px] font-medium';
</script>

<nav
	class="bg-background fixed inset-x-0 bottom-0 z-[60] flex h-[calc(3.5rem+env(safe-area-inset-bottom))] border-t pb-[env(safe-area-inset-bottom)] md:hidden"
	aria-label="Pages"
>
	{#each tabs.filter((t) => t.show) as t (t.href)}
		<a href={t.href} onclick={() => (more = false)} class={cn(tab, active(t.href) && !more ? 'text-link' : 'text-muted-foreground')} aria-current={active(t.href) ? 'page' : undefined}>
			<t.icon class="size-5" />
			<span class="truncate">{t.label}</span>
		</a>
	{/each}
	<button type="button" class={cn(tab, more || inMore ? 'text-link' : 'text-muted-foreground')} aria-expanded={more} onclick={() => (more = !more)}>
		<Menu class="size-5" />
		<span>More</span>
	</button>
</nav>

<Sheet.Root bind:open={more}>
	<Sheet.Content side="bottom" class="data-[side=bottom]:bottom-[calc(3.5rem+env(safe-area-inset-bottom))] gap-0 rounded-t-xl pb-2" showCloseButton={false}>
		<Sheet.Header class="flex-row items-center gap-3 border-b">
			<Avatar.Root class="size-9 rounded-lg">
				<Avatar.Fallback class="bg-primary text-primary-foreground rounded-lg text-xs font-semibold">{initials(session.me?.name ?? '')}</Avatar.Fallback>
			</Avatar.Root>
			<div class="grid min-w-0 leading-tight">
				<Sheet.Title class="truncate text-sm">{session.me?.name}</Sheet.Title>
				<Sheet.Description class="truncate text-xs">{session.me?.owner ? 'Owner' : `@${session.me?.username}`} · {page.url.host}</Sheet.Description>
			</div>
		</Sheet.Header>
		<div class="grid py-1">
			<button type="button" class="hover:bg-muted flex h-12 items-center gap-3 px-4 text-start" onclick={() => go('/keys')}><KeyRound class="text-muted-foreground size-5" /> Keys & models</button>
			<button type="button" class="hover:bg-muted flex h-12 items-center gap-3 px-4 text-start" onclick={() => go('/spend')}><ChartColumn class="text-muted-foreground size-5" /> Spend</button>
			{#if session.me?.owner}
				<button type="button" class="hover:bg-muted flex h-12 items-center gap-3 px-4 text-start" onclick={() => go('/roles')}><ShieldCheck class="text-muted-foreground size-5" /> Roles</button>
				<button type="button" class="hover:bg-muted flex h-12 items-center gap-3 px-4 text-start" onclick={() => go('/audit')}><ScrollText class="text-muted-foreground size-5" /> Audit log</button>
				<button type="button" class="hover:bg-muted flex h-12 items-center gap-3 px-4 text-start" onclick={() => go('/backups')}><DatabaseBackup class="text-muted-foreground size-5" /> Backups</button>
			{/if}
			<button type="button" class="hover:bg-muted flex h-12 items-center gap-3 px-4 text-start" onclick={() => go('/account')}><UserRound class="text-muted-foreground size-5" /> Account</button>
			<button type="button" class="hover:bg-muted flex h-12 items-center gap-3 px-4 text-start" onclick={() => go('/about')}><Info class="text-muted-foreground size-5" /> About</button>
			<button type="button" class="hover:bg-muted flex h-12 items-center gap-3 px-4 text-start" onclick={out}><LogOut class="text-muted-foreground size-5" /> Log out</button>
		</div>
	</Sheet.Content>
</Sheet.Root>
