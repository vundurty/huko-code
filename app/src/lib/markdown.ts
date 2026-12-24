// A small, safe Markdown for agent replies: everything is escaped first, then
// only fenced code, inline code, bold, italics, headings and lists become
// tags. No links, images or raw HTML, so a reply can't add anything clickable
// or run anything.

const esc = (s: string) => s.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;').replace(/"/g, '&quot;');

function inline(s: string): string {
	const parts = s.split(/(`[^`\n]+`)/g);
	return parts
		.map((p, i) => {
			if (i % 2 === 1) return `<code>${esc(p.slice(1, -1))}</code>`;
			return esc(p)
				.replace(/\*\*([^*\n]+)\*\*/g, '<strong>$1</strong>')
				.replace(/(^|[^*\w])\*([^*\n]+)\*(?![*\w])/g, '$1<em>$2</em>')
				.replace(/(^|[^_\w])_([^_\n]+)_(?![_\w])/g, '$1<em>$2</em>');
		})
		.join('');
}

export function markdown(src: string): string {
	const out: string[] = [];
	const lines = src.replace(/\r\n?/g, '\n').split('\n');
	let para: string[] = [];
	let list: { tag: 'ul' | 'ol'; items: string[] } | null = null;
	const flushPara = () => {
		if (para.length) out.push(`<p>${para.map(inline).join('<br>')}</p>`);
		para = [];
	};
	const flushList = () => {
		if (list) out.push(`<${list.tag}>${list.items.map((i) => `<li>${inline(i)}</li>`).join('')}</${list.tag}>`);
		list = null;
	};
	for (let i = 0; i < lines.length; i++) {
		const line = lines[i];
		const fence = line.match(/^\s*```/);
		if (fence) {
			flushPara();
			flushList();
			const code: string[] = [];
			for (i++; i < lines.length && !/^\s*```/.test(lines[i]); i++) code.push(lines[i]);
			out.push(`<pre><code>${esc(code.join('\n'))}</code></pre>`);
			continue;
		}
		const bullet = line.match(/^\s*[-*+]\s+(.*)$/);
		const num = line.match(/^\s*\d+[.)]\s+(.*)$/);
		if (bullet || num) {
			flushPara();
			const tag = bullet ? 'ul' : 'ol';
			if (list && list.tag !== tag) flushList();
			list ??= { tag, items: [] };
			list.items.push((bullet ?? num)![1]);
			continue;
		}
		const heading = line.match(/^\s*#{1,6}\s+(.*)$/);
		if (heading) {
			flushPara();
			flushList();
			out.push(`<p><strong>${inline(heading[1])}</strong></p>`);
			continue;
		}
		if (!line.trim()) {
			flushPara();
			flushList();
			continue;
		}
		flushList();
		para.push(line);
	}
	flushPara();
	flushList();
	return out.join('');
}
