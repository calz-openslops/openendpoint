<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import { RouterLink, useRoute, useRouter } from 'vue-router'
import Logo from './Logo.vue'
import Icon from './Icon.vue'
import { api } from '../api'
import { clearSession, refreshUser, session } from '../session'
import { live, onLive, startLive, stopLive } from '../live'
import { initials } from '../utils'

const route = useRoute()
const router = useRouter()
const open = ref(false)
const alertCount = ref(0)
const version = ref('0.1.0')
const clock = ref('')
let clockTimer: number | undefined
let alertTimer: number | undefined
let offLive: (() => void) | undefined

const nav = [
  { section: 'Monitor', items: [
    { name: 'dashboard', path: '/', label: 'Overview', icon: 'dashboard' },
    { name: 'agents', path: '/agents', label: 'Agents', icon: 'servers' },
    { name: 'logs', path: '/logs', label: 'Security & Logs', icon: 'terminal' },
    { name: 'alerts', path: '/alerts', label: 'Alerts', icon: 'shield', badge: true },
  ]},
  { section: 'Analyze', items: [
    { name: 'analysis', path: '/analysis', label: 'Analysis Studio', icon: 'chart' },
    { name: 'reports', path: '/reports', label: 'Energy Reports', icon: 'file' },
  ]},
  { section: 'System', items: [
    { name: 'settings', path: '/settings', label: 'Settings', icon: 'settings' },
  ]},
]

const title = computed(() => (route.meta.title as string) || 'Overview')
const subtitle = computed(() => (route.meta.subtitle as string) || '')

function isActive(path: string) {
  if (path === '/') return route.path === '/'
  return route.path === path || route.path.startsWith(path + '/')
}

function tick() {
  clock.value = new Date().toLocaleTimeString([], { hour: '2-digit', minute: '2-digit', second: '2-digit' })
}

async function loadBadge() {
  try {
    const data = await api<{ total: number }>('/alerts?status=open&limit=1')
    alertCount.value = data.total || 0
  } catch {
    /* ignore */
  }
}

async function loadVersion() {
  try {
    const health = await api<{ version: string }>('/health')
    version.value = health.version
  } catch {
    /* ignore */
  }
}

function logout() {
  clearSession()
  stopLive()
  router.push('/login')
}

watch(() => route.path, () => (open.value = false))

onMounted(() => {
  tick()
  clockTimer = window.setInterval(tick, 1000)
  loadBadge()
  loadVersion()
  api<{ id: string; username: string; role: string }>('/me')
    .then((me) => refreshUser({ id: me.id, username: me.username, role: me.role }))
    .catch(() => {
      /* api() handles expired sessions */
    })
  alertTimer = window.setInterval(loadBadge, 30000)
  startLive()
  offLive = onLive((event) => {
    if (event.type === 'alert' || event.type === 'alert_updated') loadBadge()
  })
})

onBeforeUnmount(() => {
  clearInterval(clockTimer)
  clearInterval(alertTimer)
  offLive?.()
  stopLive()
})
</script>

<template>
  <div class="app-shell">
    <div v-if="open" class="sidebar-scrim" @click="open = false"></div>
    <aside class="sidebar" :class="{ open }">
      <RouterLink to="/" class="brand">
        <Logo />
        <div>
          <div class="brand-name">PHOENIX</div>
          <div class="brand-sub">Telemetry · Security</div>
        </div>
      </RouterLink>
      <nav class="nav">
        <template v-for="group in nav" :key="group.section">
          <div class="nav-label">{{ group.section }}</div>
          <RouterLink
            v-for="item in group.items"
            :key="item.path"
            :to="item.path"
            class="nav-item"
            :class="{ active: isActive(item.path) }"
          >
            <Icon :name="item.icon" :size="17" />
            <span>{{ item.label }}</span>
            <span v-if="item.badge && alertCount > 0" class="nav-badge">{{ alertCount > 99 ? '99+' : alertCount }}</span>
          </RouterLink>
        </template>
      </nav>
      <div class="sidebar-foot">
        <div class="agent-status">
          <span class="live-dot" :class="{ off: !live.connected }"></span>
          {{ live.connected ? 'Realtime link active' : 'Reconnecting…' }}
        </div>
        <div class="sidebar-version">PHOENIX CORE v{{ version }}</div>
      </div>
    </aside>

    <div class="main">
      <header class="topbar">
        <button class="mobile-toggle" @click="open = !open" aria-label="Toggle navigation">
          <Icon name="menu" :size="18" />
        </button>
        <div class="topbar-title">
          {{ title }}<span v-if="subtitle">{{ subtitle }}</span>
        </div>
        <div class="topbar-right">
          <span class="topbar-clock">{{ clock }}</span>
          <div class="user-pill">
            <span class="username">{{ session.user?.username || 'operator' }}</span>
            <span class="badge badge-neutral" style="text-transform: capitalize">{{ session.user?.role || 'guest' }}</span>
            <div class="avatar">{{ initials(session.user?.username || 'P') }}</div>
            <button class="btn btn-icon btn-sm" style="border: none; background: transparent" title="Sign out" @click="logout">
              <Icon name="logout" :size="15" />
            </button>
          </div>
        </div>
      </header>
      <main class="content">
        <slot />
      </main>
    </div>
  </div>
</template>
