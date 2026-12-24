import { defineConfig, devices } from '@playwright/test';

// Screenshots of the app's main states with a faked API, at the phone size
// the user tests on (360×760) and on a wide screen. `npm run shots`, then look
// in e2e/shots/.
export default defineConfig({
	testDir: 'e2e',
	webServer: { command: 'npm run build && npm run preview -- --port 4173', port: 4173 },
	use: { baseURL: 'http://localhost:4173' },
	projects: [{ name: 'firefox', use: { ...devices['Desktop Firefox'] } }],
});
