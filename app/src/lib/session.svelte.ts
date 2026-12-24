// Who's logged in, and whether the server still needs its first-run setup.
import { api, type Me, type State } from '#lib/api.ts';

export const session = $state({ loaded: false, setup: false, me: null as Me | null });

export async function refresh() {
	const s = await api<State>('/state');
	session.setup = s.setup;
	session.me = s.me;
	session.loaded = true;
}

export async function logout() {
	await api('/logout', { method: 'POST' });
	session.me = null;
}
