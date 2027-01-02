<script setup lang="ts">
import { computed, onMounted } from 'vue'
import { RouterView, useRoute, useRouter } from 'vue-router'
import AppShell from './components/AppShell.vue'
import ConfirmHost from './components/ConfirmHost.vue'
import ToastHost from './components/ToastHost.vue'
import { api } from './api'
import { session } from './session'
import { startLive, stopLive } from './live'

const route = useRoute()
const router = useRouter()
const bare = computed(() => Boolean(route.meta.bare))

onMounted(async () => {
  try {
    const health = await api<{ setup_required: boolean }>('/health')
    if (health.setup_required && route.name !== 'setup') {
      router.replace('/setup')
      return
    }
    if (!health.setup_required && route.name === 'setup') {
      router.replace(session.token ? '/' : '/login')
      return
    }
  } catch {
    /* offline server: login view will show errors */
  }
  if (session.token) startLive()
})

window.addEventListener('openendpoint:unauthorized', () => {
  stopLive()
  router.push('/login')
})
</script>

<template>
  <RouterView v-if="bare" />
  <AppShell v-else-if="session.token">
    <RouterView :key="route.fullPath" />
  </AppShell>
  <RouterView v-else />
  <ToastHost />
  <ConfirmHost />
</template>
