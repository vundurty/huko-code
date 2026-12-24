import { describe, expect, it } from 'vitest';
import { ancestors, depth, leaf, parent, resolve } from './rules.ts';

describe('folder rules', () => {
	it('walks up the path', () => {
		expect(ancestors('web/src/pay/')).toEqual(['web/src/pay/', 'web/src/', 'web/']);
		expect(ancestors('/')).toEqual(['/']);
		expect(parent('web/src/')).toBe('web/');
		expect(parent('web/')).toBe('');
		expect(depth('web/src/')).toBe(1);
		expect(leaf('web/src/')).toBe('src/');
	});
	it('matches the server: nearest rule wins, person beats role', () => {
		const role = { 'web/': 'Edit', 'web/src/pay/': 'Read', 'docs/': 'Read' } as const;
		const person = { 'docs/': 'Hidden', 'web/src/': 'Read' } as const;
		expect(resolve('web/public/', person, role, 'Hidden')).toEqual({ level: 'Edit', from: 'role', at: 'web/' });
		expect(resolve('web/src/x/', person, role, 'Hidden').from).toBe('person');
		expect(resolve('web/src/pay/', person, role, 'Hidden').from).toBe('role');
		expect(resolve('docs/', person, role, 'Hidden').level).toBe('Hidden');
		expect(resolve('server/', person, role, 'Hidden')).toEqual({ level: 'Hidden', from: 'default', at: '' });
		expect(resolve('web/', { '/': 'Edit' }, {}, 'Hidden').level).toBe('Hidden');
	});
});
