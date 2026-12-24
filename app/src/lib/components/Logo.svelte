<script lang="ts">
	let { size = 28 }: { size?: number } = $props();
</script>

<!-- size-full! beats the sidebar menu button, which forces every svg inside it to 16px. -->
<span class="inline-flex shrink-0" style="width:{size}px;height:{size}px">
	<svg viewBox="0 0 64 64" class="size-full!" aria-hidden="true">
		<rect width="64" height="64" rx="12" fill="#c6f432" />
		<g fill="none" stroke="#0e0f12" stroke-linecap="round" stroke-linejoin="round">
			<path stroke-width="7" d="M17 12c-5 0-7 2-7 7v7c0 3-1 5-4 6 3 1 4 3 4 6v7c0 5 2 7 7 7" />
			<path stroke-width="7" d="M47 12c5 0 7 2 7 7v7c0 3 1 5 4 6-3 1-4 3-4 6v7c0 5-2 7-7 7" />
			<path stroke-width="10" d="M41 23.5A12 12 0 1 0 41 40.5" />
		</g>
	</svg>
</span>
