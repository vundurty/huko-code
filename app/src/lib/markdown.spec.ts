import { describe, expect, it } from 'vitest';
import { markdown } from './markdown.ts';

describe('markdown', () => {
	it('escapes everything that is not Markdown', () => {
		expect(markdown('<img src=x onerror=alert(1)> [a](javascript:x)')).toBe('<p>&lt;img src=x onerror=alert(1)&gt; [a](javascript:x)</p>');
		expect(markdown('`<b>`')).toBe('<p><code>&lt;b&gt;</code></p>');
		expect(markdown('```\n<script>\n```')).toBe('<pre><code>&lt;script&gt;</code></pre>');
	});
	it('does the common bits', () => {
		expect(markdown('Done. The **Add** button is *bigger*.\n\n- one\n- two `x`\n\n1. a\n2. b')).toBe(
			'<p>Done. The <strong>Add</strong> button is <em>bigger</em>.</p><ul><li>one</li><li>two <code>x</code></li></ul><ol><li>a</li><li>b</li></ol>',
		);
		expect(markdown('## Hi\nline one\nline two')).toBe('<p><strong>Hi</strong></p><p>line one<br>line two</p>');
		expect(markdown('snake_case_name and 2*3*4')).toBe('<p>snake_case_name and 2*3*4</p>');
	});
});
