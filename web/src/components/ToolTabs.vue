<script setup lang="ts">
import { RouterLink, useRoute } from 'vue-router'
import type { ToolTab } from '../tools'

defineProps<{ tabs: ToolTab[] }>()
const route = useRoute()
</script>

<template>
  <div class="tabs tool-tabs">
    <RouterLink
      v-for="t in tabs"
      :key="t.path"
      :to="t.path"
      class="tab"
      :class="{ active: route.path === t.path }"
    >
      {{ t.label }}
    </RouterLink>
  </div>
</template>
