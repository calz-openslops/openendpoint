<script setup lang="ts">
import { computed } from 'vue'
import icons from './icons'

const props = withDefaults(defineProps<{ name: string; size?: number | string }>(), { size: 18 })
const paths = computed(() => icons[props.name] || icons.activity)
const dim = computed(() => (typeof props.size === 'number' ? `${props.size}px` : props.size))
</script>

<template>
  <svg
    class="icon"
    :style="{ width: dim, height: dim }"
    viewBox="0 0 24 24"
    fill="none"
    stroke="currentColor"
    stroke-width="1.7"
    stroke-linecap="round"
    stroke-linejoin="round"
    aria-hidden="true"
  >
    <path v-for="(d, i) in paths" :key="i" :d="d" />
  </svg>
</template>
