// Opening a workspace: start it, wait until VS Code answers, and hand back
// the one-time link that signs this browser in on the workspace site.
import { api, type Workspaces } from '#lib/api.ts';

const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

/** Where the editor page lives, and where its back arrow returns to. */
export const editorHref = (projectId: number, from?: 'workspaces' | 'project') =>
	`/projects/${projectId}/code${from ? `?from=${from}` : ''}`;

/**
 * Starts (or finds) your workspace for a project and waits up to three
 * minutes for VS Code to answer. `stopped()` lets the caller give up early,
 * e.g. when the person leaves the page.
 */
export async function startWorkspace(projectId: number, stopped: () => boolean = () => false): Promise<{ id: number; url: string }> {
	const { id, url } = await api<{ id: number; url: string }>(`/projects/${projectId}/workspace`, { method: 'POST' });
	for (let i = 0; i < 120 && !stopped(); i++) {
		const w = await api<Workspaces>('/workspaces');
		if (w.workspaces.find((x) => x.id === id)?.ready) return { id, url };
		await sleep(1500);
	}
	throw new Error('VS Code took too long to start. Try again in a minute.');
}
