<script lang="ts">
	import { cn } from '#lib/utils.ts';
	let { class: cls = '' }: { class?: string } = $props();
</script>

<!-- The written name. Where there is no room for it, use the {c} tile (Logo) instead. -->
<span class={cn('font-heading whitespace-nowrap', cls)} aria-label="Code"
	><span class="text-link mr-[0.02em]" aria-hidden="true">{'{'}</span><span aria-hidden="true">c</span><span
		class="text-link -mr-[0.08em]"
		aria-hidden="true">{'}'}</span
	><span aria-hidden="true">ode</span></span
>
