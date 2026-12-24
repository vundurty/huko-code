// The {c}ode extension: a status bar button with what a member needs that
// VS Code doesn't have. Plain JavaScript, no build step, no dependencies.
const vscode = require('vscode');
const fs = require('fs');
const { execFile } = require('child_process');

const CODE_SERVER_PORT = 8080;

/** Ports something is listening on inside the workspace (dev servers). */
function listeningPorts() {
	const ports = new Set();
	for (const f of ['/proc/net/tcp', '/proc/net/tcp6']) {
		let text = '';
		try {
			text = fs.readFileSync(f, 'utf8');
		} catch {
			continue;
		}
		for (const line of text.split('\n').slice(1)) {
			const cols = line.trim().split(/\s+/);
			if (cols.length < 4 || cols[3] !== '0A') continue; // 0A = listening
			const port = parseInt(cols[1].split(':').pop(), 16);
			if (port && port !== CODE_SERVER_PORT && port < 32768) ports.add(port);
		}
	}
	return [...ports].sort((a, b) => a - b);
}

function root() {
	return vscode.workspace.workspaceFolders?.[0]?.uri.fsPath ?? '/workspace/project';
}

function git(args) {
	return new Promise((resolve, reject) =>
		execFile('git', args, { cwd: root() }, (err, stdout, stderr) =>
			err ? reject(new Error((stderr || err.message).trim())) : resolve(stdout.trim()),
		),
	);
}

async function preview() {
	const ports = listeningPorts();
	if (ports.length === 0) {
		vscode.window.showInformationMessage(
			'Nothing is running yet. Start your dev server in the terminal (for example npm run dev), then open the preview.',
		);
		return;
	}
	let port = ports[0];
	if (ports.length > 1) {
		const pick = await vscode.window.showQuickPick(
			ports.map((p) => ({ label: `Port ${p}`, port: p })),
			{ title: 'Which app?' },
		);
		if (!pick) return;
		port = pick.port;
	}
	// code-server turns a localhost address into its own address for that port,
	// behind the same login as the editor.
	const uri = await vscode.env.asExternalUri(vscode.Uri.parse(`http://localhost:${port}/`));
	vscode.env.openExternal(uri);
}

async function save() {
	try {
		const changes = await git(['status', '--porcelain']);
		if (!changes) {
			vscode.window.showInformationMessage('Nothing to save: no changes since your last save.');
			return;
		}
		const message = await vscode.window.showInputBox({
			title: 'Save my work',
			prompt: 'What did you change?',
			placeHolder: 'Add a sign-up form',
			validateInput: (v) => (v.trim() ? null : 'A few words, so you can find it later'),
		});
		if (!message) return;
		await git(['add', '-A']);
		await git(['commit', '-q', '-m', message.trim()]);
		vscode.window.showInformationMessage('Saved in your workspace.');
	} catch (err) {
		vscode.window.showErrorMessage(`Couldn't save: ${err.message}`);
	}
}

// Sending is done from the {c}ode bar above VS Code: it shows what's sent
// and the review it lands in.
async function submit() {
	const pick = await vscode.window.showInformationMessage(
		'Use "Send for review" in the {c}ode bar at the top of the page, above VS Code. Unsaved changes are saved for you.',
		'Open with the bar',
	);
	const url = process.env.HUKO_CONSOLE;
	const project = process.env.HUKO_PROJECT;
	if (pick && url && project) vscode.env.openExternal(vscode.Uri.parse(`${url}/projects/${project}/code`));
}

/** Brings in what was merged into main since this workspace was made. */
async function latest() {
	const branch = process.env.HUKO_BRANCH || 'main';
	try {
		if (await git(['status', '--porcelain'])) {
			vscode.window.showWarningMessage(`Save your work first ("Save my work"), then get the latest from ${branch}.`);
			return;
		}
		await git(['fetch', '-q', 'origin']);
		const before = await git(['rev-parse', 'HEAD']);
		await git(['merge', '-q', '--no-edit', `origin/${branch}`]);
		const after = await git(['rev-parse', 'HEAD']);
		vscode.window.showInformationMessage(
			before === after ? `Already up to date with ${branch}.` : `Up to date with ${branch}.`,
		);
	} catch (err) {
		if (/conflict/i.test(err.message)) {
			vscode.window.showWarningMessage(
				`Some files clash with ${branch}. Fix the marked parts (VS Code shows them in Source Control), then "Save my work".`,
			);
		} else {
			vscode.window.showErrorMessage(`Couldn't get the latest: ${err.message}`);
		}
	}
}

function openConsole() {
	const url = process.env.HUKO_CONSOLE;
	if (url) vscode.env.openExternal(vscode.Uri.parse(url));
}

async function menu() {
	const model = process.env.HUKO_MODEL;
	const items = [
		{ label: '$(globe) Open a preview', run: preview },
		{ label: '$(git-commit) Save my work', run: save },
		{ label: '$(send) Send for review', run: submit },
		{ label: '$(repo-pull) Get the latest from main', run: latest },
		{ label: '$(home) Open the console', run: openConsole },
	];
	const pick = await vscode.window.showQuickPick(items, {
		title: model ? `{c}ode · AI model: ${model}` : '{c}ode · No AI model yet (Keys & models in the console)',
	});
	if (pick) pick.run();
}

function activate(context) {
	const item = vscode.window.createStatusBarItem(vscode.StatusBarAlignment.Left, 1000);
	item.text = '{c}ode';
	item.tooltip = process.env.HUKO_MODEL
		? `Preview, save, console · AI model: ${process.env.HUKO_MODEL}`
		: 'Preview, save, console · No AI model yet: the owner adds a key on Keys & models';
	item.command = 'huko.menu';
	item.show();
	context.subscriptions.push(
		item,
		vscode.commands.registerCommand('huko.menu', menu),
		vscode.commands.registerCommand('huko.preview', preview),
		vscode.commands.registerCommand('huko.save', save),
		vscode.commands.registerCommand('huko.submit', submit),
		vscode.commands.registerCommand('huko.latest', latest),
		vscode.commands.registerCommand('huko.console', openConsole),
	);
}

function deactivate() {}

module.exports = { activate, deactivate };
