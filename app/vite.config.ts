import adapter from '@sveltejs/adapter-static';
import { sveltekit } from '@sveltejs/kit/vite';
import tailwindcss from '@tailwindcss/vite';
import { defineConfig } from 'vitest/config';

export default defineConfig({
	plugins: [
		tailwindcss(),
		sveltekit({
			compilerOptions: {
				runes: ({ filename }) =>
					filename.split(/[/\\]/).includes('node_modules') ? undefined : true,
			},
			// Static files: the Rust API serves them, with 200.html for every app route.
			adapter: adapter({ fallback: '200.html' }),
			// Scripts only from Code itself (SvelteKit adds the hash of its one
			// startup script). Frames are narrowed to this server's workspace
			// and preview sites by Caddy's header, which also forbids framing
			// the console (see phase0/Caddyfile.try).
			csp: {
				mode: 'hash',
				directives: {
					'default-src': ['self'],
					'script-src': ['self'],
					'style-src': ['self', 'unsafe-inline'],
					'img-src': ['self', 'data:', 'blob:'],
					'font-src': ['self'],
					'connect-src': ['self'],
					'frame-src': ['https:'],
					'object-src': ['none'],
					'base-uri': ['self'],
				},
			},
		}),
	],
	test: {
		expect: { requireAssertions: true },
		include: ['src/**/*.{test,spec}.ts'],
	},
});
