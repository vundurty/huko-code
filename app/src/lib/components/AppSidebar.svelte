<script lang="ts">
	// The console's left menu. Owners see every page; everyone else sees their projects.
	import { goto } from '$app/navigation';
	import { page } from '$app/state';
	import FolderGit2 from '@lucide/svelte/icons/folder-git-2';
	import GitPullRequest from '@lucide/svelte/icons/git-pull-request';
	import Users from '@lucide/svelte/icons/users';
	import SquareTerminal from '@lucide/svelte/icons/square-terminal';
	import ShieldCheck from '@lucide/svelte/icons/shield-check';
	import ScrollText from '@lucide/svelte/icons/scroll-text';
	import KeyRound from '@lucide/svelte/icons/key-round';
	import ChartColumn from '@lucide/svelte/icons/chart-column';
	import ChevronsUpDown from '@lucide/svelte/icons/chevrons-up-down';
	import LogOut from '@lucide/svelte/icons/log-out';
	import UserRound from '@lucide/svelte/icons/user-round';
	import Info from '@lucide/svelte/icons/info';
	import DatabaseBackup from '@lucide/svelte/icons/database-backup';
	import Logo from '#lib/components/Logo.svelte';
	import Wordmark from '#lib/components/Wordmark.svelte';
	import * as Avatar from '#lib/components/ui/avatar/index.ts';
	import * as DropdownMenu from '#lib/components/ui/dropdown-menu/index.ts';
	import * as Sidebar from '#lib/components/ui/sidebar/index.ts';
	import { initials } from '#lib/format.ts';
	import { logout, session } from '#lib/session.svelte.ts';

	const items = $derived([
		{ href: '/', label: 'Projects', icon: FolderGit2, show: true },
		{ href: '/reviews', label: 'Reviews', icon: GitPullRequest, show: true },
		{ href: '/workspaces', label: 'Workspaces', icon: SquareTerminal, show: true },
		{ href: '/people', label: 'People', icon: Users, show: session.me?.owner },
		{ href: '/roles', label: 'Roles', icon: ShieldCheck, show: session.me?.owner },
		{ href: '/keys', label: 'Keys & models', icon: KeyRound, show: true },
		{ href: '/spend', label: 'Spend', icon: ChartColumn, show: true },
		{ href: '/audit', label: 'Audit log', icon: ScrollText, show: session.me?.owner },
		{ href: '/backups', label: 'Backups', icon: DatabaseBackup, show: session.me?.owner },
	]);
	const path = $derived(page.url.pathname);
	const active = (href: string) => (href === '/' ? path === '/' || path.startsWith('/projects') : path.startsWith(href));

	async function out() {
		await logout();
		goto('/login');
	}
</script>

<Sidebar.Root collapsible="icon">
	<Sidebar.Header>
		<Sidebar.Menu>
			<Sidebar.MenuItem>
				<Sidebar.MenuButton size="lg" class="pointer-events-none">
					<span class="hidden group-data-[collapsible=icon]:flex"><Logo size={32} /></span>
					<div class="grid leading-tight group-data-[collapsible=icon]:hidden">
						<Wordmark class="text-xl" />
						<span class="text-muted-foreground truncate text-xs">{page.url.host}</span>
					</div>
				</Sidebar.MenuButton>
			</Sidebar.MenuItem>
		</Sidebar.Menu>
	</Sidebar.Header>
	<Sidebar.Content>
		<Sidebar.Group>
			<Sidebar.Menu>
				{#each items.filter((i) => i.show) as item (item.href)}
					<Sidebar.MenuItem>
						<Sidebar.MenuButton isActive={active(item.href)} tooltipContent={item.label}>
							{#snippet child({ props })}
								<a href={item.href} {...props}>
									<item.icon />
									<span>{item.label}</span>
								</a>
							{/snippet}
						</Sidebar.MenuButton>
					</Sidebar.MenuItem>
				{/each}
			</Sidebar.Menu>
		</Sidebar.Group>
	</Sidebar.Content>
	<Sidebar.Footer>
		<Sidebar.Menu>
			<Sidebar.MenuItem>
				<DropdownMenu.Root>
					<DropdownMenu.Trigger>
						{#snippet child({ props })}
							<Sidebar.MenuButton size="lg" {...props}>
								<Avatar.Root class="size-8 rounded-lg">
									<Avatar.Fallback class="bg-primary text-primary-foreground rounded-lg text-xs font-semibold">
										{initials(session.me?.name ?? '')}
									</Avatar.Fallback>
								</Avatar.Root>
								<div class="grid flex-1 text-left leading-tight">
									<span class="truncate text-sm font-medium">{session.me?.name}</span>
									<span class="text-muted-foreground truncate text-xs">
										{session.me?.owner ? 'Owner' : `@${session.me?.username}`}
									</span>
								</div>
								<ChevronsUpDown class="ms-auto" />
							</Sidebar.MenuButton>
						{/snippet}
					</DropdownMenu.Trigger>
					<DropdownMenu.Content side="top" align="start" class="w-56">
						<DropdownMenu.Item onSelect={() => goto('/account')}><UserRound /> Account</DropdownMenu.Item>
						<DropdownMenu.Item onSelect={() => goto('/about')}><Info /> About {'{c}'}ode</DropdownMenu.Item>
						<DropdownMenu.Separator />
						<DropdownMenu.Item onSelect={out}><LogOut /> Log out</DropdownMenu.Item>
					</DropdownMenu.Content>
				</DropdownMenu.Root>
			</Sidebar.MenuItem>
		</Sidebar.Menu>
	</Sidebar.Footer>
	<Sidebar.Rail />
</Sidebar.Root>
