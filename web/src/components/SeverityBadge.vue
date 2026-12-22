<script setup lang="ts">
import { computed } from 'vue'

const props = defineProps<{ severity: string; status?: string }>()
const level = computed(() => (props.severity || 'info').toLowerCase())
const label = computed(() => {
  if (props.status) return props.status
  return level.value === 'security' ? 'threat' : level.value
})
</script>

<template>
  <span class="badge" :class="`badge-${level}`">{{ label }}</span>
</template>
