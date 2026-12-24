<script lang="ts">
	// A preview inside the console, full page. Opened with ?start=1 (from VS
	// Code, a review or a chat) it starts or refreshes the preview first.
	import { page } from '$app/state';
	import PreviewView from '#lib/components/PreviewView.svelte';

	const key = $derived(page.params.key ?? '');
	const start = page.url.searchParams.get('start') === '1';
	if (start) history.replaceState(history.state, '', `/previews/${page.params.key}`);
</script>

<div class="fixed inset-0">
	{#key key}<PreviewView {key} {start} />{/key}
</div>
