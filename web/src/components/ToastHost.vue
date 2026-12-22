<script setup lang="ts">
import { toasts, dismissToast } from '../toast'
import Icon from './Icon.vue'
</script>

<template>
  <div class="toast-host">
    <div v-for="t in toasts" :key="t.id" class="toast" :class="t.type" @click="dismissToast(t.id)">
      <Icon :name="t.type === 'error' ? 'alert' : t.type === 'success' ? 'check' : 'bell'" :size="16" />
      <div>{{ t.message }}</div>
    </div>
  </div>
</template>
