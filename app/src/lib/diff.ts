// Reads the text of `git diff` into files and lines for the review page.

export type DiffLine =
	| { kind: 'hunk'; text: string }
	| { kind: 'add' | 'del' | 'ctx'; text: string; old: number | null; new: number | null }
	| { kind: 'note'; text: string };

export type DiffFile = {
	path: string;
	from: string | null;
	status: 'added' | 'deleted' | 'renamed' | 'changed';
	binary: boolean;
	added: number;
	removed: number;
	lines: DiffLine[];
};

/** `a/src/x.ts` → `src/x.ts`; git puts names with odd characters in quotes. */
function name(s: string): string {
	let t = s.trim();
	if (t.startsWith('"') && t.endsWith('"')) t = t.slice(1, -1).replace(/\\(["\\])/g, '$1');
	return t.replace(/^[ab]\//, '');
}

export function parseDiff(text: string): DiffFile[] {
	const files: DiffFile[] = [];
	let f: DiffFile | null = null;
	let oldNo = 0;
	let newNo = 0;
	let inHunk = false;
	for (const line of text.split('\n')) {
		if (line.startsWith('diff --git ')) {
			// "diff --git a/x b/x": a fallback name until ---/+++ or rename lines.
			const rest = line.slice(11);
			const half = rest.length >= 3 ? rest.slice(Math.floor((rest.length + 1) / 2)) : rest;
			f = { path: name(half), from: null, status: 'changed', binary: false, added: 0, removed: 0, lines: [] };
			files.push(f);
			inHunk = false;
			continue;
		}
		if (!f) continue;
		if (!inHunk) {
			if (line.startsWith('new file mode')) f.status = 'added';
			else if (line.startsWith('deleted file mode')) f.status = 'deleted';
			else if (line.startsWith('rename from ')) {
				f.from = name(line.slice(12));
				f.status = 'renamed';
			} else if (line.startsWith('rename to ')) f.path = name(line.slice(10));
			else if (line.startsWith('Binary files ')) f.binary = true;
			else if (line.startsWith('+++ ') && line !== '+++ /dev/null') f.path = name(line.slice(4));
			else if (line.startsWith('--- ') && line !== '--- /dev/null' && f.status === 'deleted') f.path = name(line.slice(4));
		}
		const h = /^@@ -(\d+)(?:,\d+)? \+(\d+)(?:,\d+)? @@(.*)$/.exec(line);
		if (h) {
			inHunk = true;
			oldNo = Number(h[1]);
			newNo = Number(h[2]);
			f.lines.push({ kind: 'hunk', text: line });
			continue;
		}
		if (!inHunk) continue;
		if (line.startsWith('+')) {
			f.lines.push({ kind: 'add', text: line.slice(1), old: null, new: newNo++ });
			f.added++;
		} else if (line.startsWith('-')) {
			f.lines.push({ kind: 'del', text: line.slice(1), old: oldNo++, new: null });
			f.removed++;
		} else if (line.startsWith(' ')) {
			f.lines.push({ kind: 'ctx', text: line.slice(1), old: oldNo++, new: newNo++ });
		} else if (line.startsWith('\\')) {
			f.lines.push({ kind: 'note', text: line.slice(2) });
		}
	}
	return files;
}
