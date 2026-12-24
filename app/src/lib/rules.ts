// Folder rules, worked out in the browser so the screen updates as the owner
// clicks. Same logic as the server's (crates/api/src/rules.rs): the nearest
// folder with a rule wins, a person's own rule beats their role's at the same
// folder, and with no rule up the path the role's default applies. "/" is the
// files at the top of the project and covers only those.
import type { Level } from '#lib/api.ts';

export function ancestors(path: string): string[] {
	if (path === '/') return ['/'];
	const out = [path];
	let cur = path.replace(/\/$/, '');
	while (cur.includes('/')) {
		cur = cur.slice(0, cur.lastIndexOf('/'));
		out.push(cur + '/');
	}
	return out;
}

export type Resolution = { level: Level; from: 'person' | 'role' | 'default'; at: string };

export function resolve(
	path: string,
	person: Record<string, Level>,
	role: Record<string, Level>,
	fallback: Level,
): Resolution {
	for (const p of ancestors(path)) {
		if (person[p]) return { level: person[p], from: 'person', at: p };
		if (role[p]) return { level: role[p], from: 'role', at: p };
	}
	return { level: fallback, from: 'default', at: '' };
}

/** The parent folder of "a/b/", or "" for a top-level folder. */
export function parent(path: string): string {
	const a = ancestors(path);
	return a.length > 1 ? a[1] : '';
}

export function depth(path: string): number {
	return path === '/' ? 0 : ancestors(path).length - 1;
}

/** "web/src/" → "src/". */
export function leaf(path: string): string {
	const parts = path.replace(/\/$/, '').split('/');
	return parts[parts.length - 1] + '/';
}
