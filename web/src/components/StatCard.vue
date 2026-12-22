<script setup lang="ts">
import Icon from './Icon.vue'

withDefaults(
  defineProps<{
    label: string
    value: string
    hint?: string
    icon?: string
    tone?: 'default' | 'warn' | 'crit' | 'good' | 'security'
  }>(),
  { icon: 'activity', tone: 'default', hint: '' },
)
</script>

<template>
  <div class="card stat" :class="tone !== 'default' ? `tone-${tone}` : ''">
    <div class="stat-top">
      <span class="stat-icon"><Icon :name="icon" :size="15" /></span>
      <span>{{ label }}</span>
    </div>
    <div class="stat-value">{{ value }}</div>
    <div v-if="hint" class="stat-hint">{{ hint }}</div>
  </div>
</template>
