import { describe, expect, it } from 'vitest';
import { parseDiff } from './diff.ts';

const sample = `diff --git a/src/app.ts b/src/app.ts
index 1111111..2222222 100644
--- a/src/app.ts
+++ b/src/app.ts
@@ -1,3 +1,4 @@ export function main() {
 const a = 1;
-const b = 2;
+const b = 3;
+const c = 4;
 run(a, b);
diff --git a/new.txt b/new.txt
new file mode 100644
index 0000000..3333333
--- /dev/null
+++ b/new.txt
@@ -0,0 +1 @@
+hello
\\ No newline at end of file
diff --git a/old.txt b/old.txt
deleted file mode 100644
index 4444444..0000000
--- a/old.txt
+++ /dev/null
@@ -1 +0,0 @@
-bye
diff --git a/a b.txt b/c d.txt
similarity index 100%
rename from a b.txt
rename to c d.txt
diff --git a/logo.png b/logo.png
new file mode 100644
index 0000000..5555555
Binary files /dev/null and b/logo.png differ
`;

describe('parseDiff', () => {
	const files = parseDiff(sample);
	it('finds every file', () => {
		expect(files.map((f) => [f.path, f.status])).toEqual([
			['src/app.ts', 'changed'],
			['new.txt', 'added'],
			['old.txt', 'deleted'],
			['c d.txt', 'renamed'],
			['logo.png', 'added'],
		]);
	});
	it('counts and numbers lines', () => {
		const f = files[0];
		expect([f.added, f.removed]).toEqual([2, 1]);
		expect(f.lines[0]).toEqual({ kind: 'hunk', text: '@@ -1,3 +1,4 @@ export function main() {' });
		expect(f.lines[2]).toEqual({ kind: 'del', text: 'const b = 2;', old: 2, new: null });
		expect(f.lines[4]).toEqual({ kind: 'add', text: 'const c = 4;', old: null, new: 3 });
		expect(f.lines[5]).toEqual({ kind: 'ctx', text: 'run(a, b);', old: 3, new: 4 });
	});
	it('keeps notes, renames and binaries', () => {
		expect(files[1].lines.at(-1)).toEqual({ kind: 'note', text: 'No newline at end of file' });
		expect(files[3].from).toBe('a b.txt');
		expect(files[4].binary).toBe(true);
	});
});
