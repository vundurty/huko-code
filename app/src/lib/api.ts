// The console's API client. Every call goes to the same server that served
// the app; the session cookie rides along on its own.

export class ApiError extends Error {
	constructor(
		message: string,
		public status: number,
	) {
		super(message);
	}
}

export async function api<T = unknown>(
	path: string,
	opts: { method?: string; body?: unknown } = {},
): Promise<T> {
	const res = await fetch(`/api${path}`, {
		method: opts.method ?? (opts.body === undefined ? 'GET' : 'POST'),
		headers: opts.body === undefined ? {} : { 'content-type': 'application/json' },
		body: opts.body === undefined ? undefined : JSON.stringify(opts.body),
	});
	const data = await res.json().catch(() => ({}));
	if (!res.ok) throw new ApiError(data.error ?? `Something went wrong (${res.status}).`, res.status);
	return data as T;
}

export type Me = { id: number; name: string; username: string; owner: boolean; two_step: boolean };
export type Account = Me & { backup_left: number };
export type State = { setup: boolean; me: Me | null; source?: string; version?: string };

export type Level = 'Hidden' | 'Read' | 'Edit';
export const LEVELS: Level[] = ['Hidden', 'Read', 'Edit'];

export type Switches = {
	editor: boolean;
	terminal: boolean;
	review: boolean;
	merge: boolean;
	push: boolean;
	files: boolean;
	see_all: boolean;
	chat_only: boolean;
	manage_people: boolean;
};

export type Role = {
	id: number;
	name: string;
	builtin: string | null;
	copied_from: string | null;
	switches: Switches;
	default_level: Level;
	members: number;
};

export type PersonProject = { id: number; name: string; role_id: number; role: string };
export type Person = {
	id: number;
	name: string;
	username: string;
	owner: boolean;
	created: number;
	last_seen: number | null;
	two_step: boolean;
	/** Their own AI budget: null = the server's default, -1 = no limit. */
	budget_cents: number | null;
	/** May use their own AI keys on projects where they're chat-only. */
	own_keys_chat: boolean;
	projects: PersonProject[];
};
export type Invite = {
	id: number;
	name: string;
	role: string;
	projects: string[];
	created: number;
	expires: number;
	/** The unused link's token; null for invites made before links were kept. */
	token: string | null;
};

export type Project = {
	id: number;
	name: string;
	repo: string;
	branch: string;
	synced: number | null;
	sync_error: string | null;
	members: number;
	my_role: string | null;
	can_open: boolean;
	why_not: string | null;
	/** The project has a preview command, so its work can be previewed. */
	has_preview: boolean;
	/** May chat with an agent here (M6). */
	can_chat: boolean;
};

export type Workspace = {
	id: number;
	project_id: number;
	project: string;
	user_id: number;
	user: string;
	mine: boolean;
	running: boolean;
	ready: boolean;
	started: number | null;
	memory_mb: number | null;
};
export type Workspaces = { workspaces: Workspace[]; max: number; idle_minutes: number; available: boolean };

export type Server = {
	ram: { total_mb: number; used_mb: number; swap_total_mb: number; swap_used_mb: number } | null;
	disk: { total_mb: number; used_mb: number } | null;
	code: {
		workspaces_running: number;
		workspaces_max: number;
		workspaces_used_mb: number;
		workspace_memory_mb: number;
		previews_running: number;
		previews_max: number;
		preview_memory_mb: number;
	} | null;
	/** Code's share of the server, MB; 0 = the whole server. */
	share: { memory_mb: number; disk_mb: number };
	/** What Code holds now: its services' memory, the limits of what's open, its disk. */
	using: { core_mb: number; committed_mb: number; actual_mb: number; disk_mb: number } | null;
};

export type Member = {
	id: number;
	name: string;
	username: string;
	role_id: number;
	role: string;
	see_all: boolean;
	chat_only: boolean;
};

export type ProjectDetail = Omit<Project, 'members' | 'my_role'> & {
	public_key: string;
	members: Member[];
	folders: string[];
	files: string[];
	/** Run on every review in a clean container; null = no checks. */
	check_command: string | null;
	/** Serves the project for previews; null = no previews. */
	preview_command: string | null;
	preview_port: number;
};

/** A preview: `w<workspace>` (someone's work) or `r<review>`. */
export type Preview = {
	key: string;
	project_id: number;
	project: string;
	title: string;
	review: number | null;
	workspace: number | null;
	has_command: boolean;
	running: boolean;
	ready: boolean;
	started: number | null;
	exit_code: number | null;
	commit: string;
	log: string;
	url: string;
};

export type Resolved = {
	path: string;
	level: Level;
	from: 'person' | 'role' | 'default';
	at: string;
	own: boolean;
};

export type Access = {
	subject: string;
	label: string;
	default: Level;
	see_all: boolean;
	chat_only: boolean;
	rules: Record<string, Level>;
	role_rules: Record<string, Level>;
	folders: Resolved[];
	files: string[];
};

export type Check = {
	read: boolean;
	write: boolean;
	default_branch: string | null;
	/** No commits yet: importing it makes the first one (a README). */
	empty: boolean;
	problem: string | null;
};

export type Backup = { name: string; size: number; at: number; kind: 'daily' | 'asked' | 'update' };
export type BackupsOverview = {
	backups: Backup[];
	recovery_key_at: number | null;
	error: string | null;
	/** When the daily backup is made: HH:MM, UTC. */
	time: string;
	keep_daily: number;
	keep_asked: number;
	keep_update: number;
	/** Copies off this server (null: off). */
	offsite: Offsite | null;
};
export type Offsite = {
	endpoint: string;
	bucket: string;
	region: string;
	prefix: string;
	access_key: string;
	copies: number;
	last: { name: string; at: number } | null;
	error: string | null;
};
export type AuditEntry = { id: number; at: number; actor: string | null; action: string; detail: string };

// Keys, models, budgets and spend (M3). Money from the server is in
// millionths of a dollar ("micros"); budgets are in cents.
export type Format = 'anthropic' | 'chat' | 'responses';
export type AiKind = { id: string; label: string; url: boolean; key: boolean; owner_only: boolean };
export type AiModel = {
	id: number;
	upstream: string;
	name: string;
	price_in: number | null;
	price_out: number | null;
	price_cache_read: number | null;
	price_cache_write: number | null;
	context: number | null;
};
export type AiProvider = {
	id: number;
	kind: string;
	kind_label: string;
	name: string;
	slug: string;
	base_url: string | null;
	key_last4: string | null;
	everyone: boolean;
	people: number[];
	tested: number | null;
	test_error: string | null;
	own: boolean;
	formats: Format[];
	models: AiModel[];
};
export type UsableModel = { name: string; provider: string; own: boolean; formats: Format[]; context: number | null; priced: boolean };
export type AiOverview = {
	kinds: AiKind[];
	team: AiProvider[];
	mine: AiProvider[];
	models: UsableModel[];
	model: string | null;
	my_model: string | null;
	server_model: string | null;
	budget_cents: number | null;
	spent: number;
	default_budget_cents: number | null;
	people: { id: number; name: string }[];
	/** Codex is in workspaces (the owner turned it on). */
	codex: boolean;
};
export type Spend = {
	month: string;
	start: number;
	end: number;
	total: number;
	people: { user_id: number | null; name: string; spent: number; own_spent: number; calls: number; budget_cents: number | null }[];
	models: { model: string; spent: number; calls: number; input: number; output: number }[];
	days: { day: string; spent: number }[];
	unpriced: string[];
};

/** Which agents a provider's formats reach. */
export function agentsFor(formats: Format[], codex = false): string[] {
	const out: string[] = [];
	if (formats.includes('anthropic')) out.push('Claude Code');
	if (formats.includes('chat')) out.push('opencode');
	if (codex && formats.includes('responses')) out.push('Codex');
	return out;
}

export type ReviewState = 'open' | 'merged' | 'closed';
export type ReviewRow = {
	id: number;
	project_id: number;
	project: string;
	author: string;
	mine: boolean;
	title: string;
	state: ReviewState;
	created: number;
	updated: number;
	base: string;
	comments: number;
	/** The last word from someone who can merge. */
	verdict: 'approved' | 'changes' | null;
};
export type Reviews = { reviews: ReviewRow[]; counts: Record<ReviewState, number> };
export type ReviewEvent = {
	id: number;
	at: number;
	user: string;
	kind: 'sent' | 'updated' | 'comment' | 'approved' | 'changes' | 'merged' | 'closed' | 'reopened';
	text: string;
	head: string | null;
};
export type ReviewCommit = { sha: string; author: string; at: number; subject: string };
export type ReviewFile = { path: string; from: string | null; added: number | null; removed: number | null };
export type Review = {
	id: number;
	project_id: number;
	project: string;
	repo: string;
	author: string;
	mine: boolean;
	title: string;
	body: string;
	base: string;
	head: string;
	state: ReviewState;
	created: number;
	updated: number;
	merged_by: string | null;
	merged_at: number | null;
	merge_sha: string | null;
	from_workspace: boolean;
	events: ReviewEvent[];
	commits: ReviewCommit[];
	files: ReviewFile[];
	merge:
		| { state: 'clean' | 'already' }
		| { state: 'conflicts'; files: string[] }
		| { state: 'unknown'; error: string }
		| null;
	/** The last check run, and whether it was for an older version. */
	checks: ReviewCheck | null;
	has_checks: boolean;
	can: { preview: boolean; merge: boolean; approve: boolean; comment: boolean; close: boolean; reopen: boolean; run_checks: boolean; read_log: boolean };
};
export type ReviewCheck = {
	id: number;
	state: 'running' | 'passed' | 'failed' | 'error';
	started: number;
	finished: number | null;
	seconds: number | null;
	exit_code: number | null;
	old: boolean;
};

// Chats (M6): each chat is its own piece of work with its own preview and
// review. Chat-only members never get steps, only filtered replies.
export type ChatReview = { id: number; state: ReviewState };
export type ChatRow = { id: number; title: string; busy: boolean; updated: number; review: ChatReview | null };
export type ChatModel = { name: string; agent: string };
export type ChatList = {
	project: { id: number; name: string; branch: string };
	chats: ChatRow[];
	models: ChatModel[];
	default_model: string | null;
	chat_only: boolean;
	can_send: boolean;
	editor: boolean;
	has_preview: boolean;
	/** No folder is open to them yet: nothing for the agent to work on. */
	sees_nothing: boolean;
	/** Cents this month; null = no limit. */
	budget_cents: number | null;
	/** Micros this month, on team keys. */
	spent: number;
};
export type ChatItem = { id: number; kind: 'me' | 'text' | 'step' | 'done' | 'error'; text: string; created: number };
export type Chat = {
	id: number;
	title: string;
	project_id: number;
	project: string;
	workspace_id: number;
	model: string | null;
	agent: string | null;
	busy: boolean;
	since: number | null;
	updated: number;
	chat_only: boolean;
	review: ChatReview | null;
	items: ChatItem[];
};
