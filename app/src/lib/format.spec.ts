import { describe, expect, it } from 'vitest';
import { ago, initials, repoName, until, gb } from './format.ts';

describe('format', () => {
	it('says how long ago', () => {
		const now = 1_000_000;
		expect(ago(null, now)).toBe('Never');
		expect(ago(now - 10, now)).toBe('Just now');
		expect(ago(now - 720, now)).toBe('12 min ago');
		expect(ago(now - 3 * 3600, now)).toBe('3 h ago');
		expect(ago(now - 90000, now)).toBe('Yesterday');
		expect(ago(now - 5 * 86400, now)).toBe('5 days ago');
		expect(until(now + 6.5 * 86400, now)).toBe('in 6 days');
		expect(until(now - 1, now)).toBe('ended');
	});
	it('makes initials and repo names', () => {
		expect(initials('Asha Kumar')).toBe('AK');
		expect(initials('ravi')).toBe('R');
		expect(repoName('yourteam/shop-web')).toBe('shop-web');
	});
});

describe('gb', () => {
	it('shows MB below a gigabyte, one decimal below 10 GB, whole above', () => {
		expect(gb(768)).toBe('768 MB');
		expect(gb(1536)).toBe('1.5 GB');
		expect(gb(3788)).toBe('3.7 GB');
		expect(gb(2048)).toBe('2 GB');
		expect(gb(38 * 1024 + 300)).toBe('38 GB');
		expect(gb(-5)).toBe('0 MB');
	});
});
