// Small text helpers for the console.

/** "just now", "12 min ago", "3 h ago", "yesterday", "5 days ago", or a date. */
export function ago(ts: number | null | undefined, now = Date.now() / 1000): string {
	if (!ts) return 'Never';
	const s = Math.max(0, now - ts);
	if (s < 60) return 'Just now';
	if (s < 3600) return `${Math.floor(s / 60)} min ago`;
	if (s < 86400) return `${Math.floor(s / 3600)} h ago`;
	if (s < 2 * 86400) return 'Yesterday';
	if (s < 30 * 86400) return `${Math.floor(s / 86400)} days ago`;
	return new Date(ts * 1000).toLocaleDateString();
}

/** "in 6 days", "in 5 h". */
export function until(ts: number, now = Date.now() / 1000): string {
	const s = ts - now;
	if (s <= 0) return 'ended';
	if (s < 3600) return `in ${Math.ceil(s / 60)} min`;
	if (s < 86400) return `in ${Math.floor(s / 3600)} h`;
	return `in ${Math.floor(s / 86400)} days`;
}

export function initials(name: string): string {
	const parts = name.trim().split(/\s+/);
	return ((parts[0]?.[0] ?? '') + (parts.length > 1 ? (parts.at(-1)?.[0] ?? '') : '')).toUpperCase();
}

/** "yourteam/shop-web" → "shop-web". */
export function repoName(repo: string): string {
	return repo.split('/').pop() ?? repo;
}

/** Millionths of a dollar → "$1.23"; tiny amounts → "<$0.01". */
export function money(micros: number): string {
	if (micros === 0) return '$0';
	if (micros < 10_000) return '<$0.01';
	const d = micros / 1e6;
	return `$${d.toLocaleString('en-US', { minimumFractionDigits: 2, maximumFractionDigits: 2 })}`;
}

/** Cents → "$20" or "$12.50". */
export function cents(c: number): string {
	return `$${(c / 100).toLocaleString('en-US', { minimumFractionDigits: c % 100 ? 2 : 0, maximumFractionDigits: 2 })}`;
}

/** 128000 → "128k", 1000000 → "1M". */
export function tokens(n: number | null | undefined): string {
	if (!n) return '—';
	if (n >= 1_000_000) return `${+(n / 1_000_000).toFixed(1)}M`;
	if (n >= 1000) return `${Math.round(n / 1000)}k`;
	return String(n);
}

/** Megabytes → "768 MB", "1.5 GB", "38 GB". */
export function gb(mb: number): string {
	if (mb < 1000) return `${Math.max(0, Math.round(mb))} MB`;
	const g = mb / 1024;
	return `${g < 10 ? g.toFixed(1).replace(/\.0$/, '') : Math.round(g)} GB`;
}
