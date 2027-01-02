<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import { RouterLink, useRoute, useRouter } from 'vue-router'
import Logo from './Logo.vue'
import Icon from './Icon.vue'
import { api } from '../api'
import { clearSession, refreshUser, session } from '../session'
import { live, onLive, startLive, stopLive } from '../live'
import { theme, toggleTheme } from '../theme'
import { PLATFORM_TOOLS } from '../tools'
import { initials } from '../utils'
import type { HealthInfo } from '../types'

const SIDEBAR_KEY = 'openendpoint.sidebar.collapsed'

const route = useRoute()
const router = useRouter()
const collapsed = ref(readCollapsed())
const mobileOpen = ref(false)
const alertCount = ref(0)
const taskActiveCount = ref(0)
const taskFailedCount = ref(0)
const healthInfo = ref<HealthInfo | null>(null)
let alertTimer: number | undefined
let offLive: (() => void) | undefined

function readCollapsed(): boolean {
  try {
    return localStorage.getItem(SIDEBAR_KEY) === '1'
  } catch {
    return false
  }
}

function toggleSidebar() {
  if (window.innerWidth <= 900) {
    mobileOpen.value = !mobileOpen.value
  } else {
    collapsed.value = !collapsed.value
    try {
      localStorage.setItem(SIDEBAR_KEY, collapsed.value ? '1' : '0')
    } catch {
      /* ignore */
    }
  }
}

const title = computed(() => (route.meta.title as string) || 'Home')

function isToolActive(basePath: string) {
  return route.path === basePath || route.path.startsWith(basePath + '/')
}

function isPathActive(path: string) {
  if (path === '/') return route.path === '/'
  return route.path === path || route.path.startsWith(path + '/')
}

const taskBadgeCount = computed(() => (taskActiveCount.value > 0 ? taskActiveCount.value : taskFailedCount.value))

async function loadBadge() {
  try {
    const [alertsRes, tasksRes] = await Promise.all([
      api<{ total: number }>('/alerts?status=open&limit=1'),
      api<{ active: number; failed: number }>('/tasks/summary'),
    ])
    alertCount.value = alertsRes.total || 0
    taskActiveCount.value = tasksRes.active || 0
    taskFailedCount.value = tasksRes.failed || 0
  } catch {
    /* ignore */
  }
}

async function loadHealth() {
  try {
    healthInfo.value = await api<HealthInfo>('/health')
  } catch {
    /* ignore */
  }
}

function logout() {
  clearSession()
  stopLive()
  router.push('/login')
}

watch(() => route.path, () => (mobileOpen.value = false))

onMounted(() => {
  loadBadge()
  loadHealth()
  api<{ id: string; username: string; role: string }>('/me')
    .then((me) => refreshUser({ id: me.id, username: me.username, role: me.role }))
    .catch(() => {
      /* api() handles expired sessions */
    })
  alertTimer = window.setInterval(loadBadge, 30000)
  startLive()
  offLive = onLive((event) => {
    if (['alert', 'alert_updated', 'deployments_changed', 'remote_action', 'software_updated', 'agent_updated'].includes(event.type)) {
      loadBadge()
    }
  })
})

onBeforeUnmount(() => {
  clearInterval(alertTimer)
  offLive?.()
  stopLive()
})
</script>

<template>
  <div class="app-shell" :class="{ 'sidebar-collapsed': collapsed }">
    <div v-if="mobileOpen" class="sidebar-scrim" @click="mobileOpen = false"></div>

    <aside class="sidebar" :class="{ open: mobileOpen }">
      <div class="sidebar-top">
        <RouterLink to="/" class="brand">
          <Logo />
          <div class="brand-text">
            <div class="brand-name">openendpoint</div>
            <div class="brand-sub">endpoint cybersecurity</div>
          </div>
        </RouterLink>
        <button
          class="btn btn-icon btn-sm sidebar-close-btn"
          title="Close sidebar"
          aria-label="Close sidebar"
          @click="toggleSidebar"
        >
          <Icon name="chevronLeft" :size="15" />
        </button>
      </div>

      <nav class="nav">
        <RouterLink to="/" class="nav-item" :class="{ active: isPathActive('/') }">
          <Icon name="grid" :size="17" />
          <span>Home</span>
        </RouterLink>

        <div class="nav-label">Tools</div>
        <RouterLink
          v-for="tool in PLATFORM_TOOLS"
          :key="tool.id"
          :to="tool.basePath"
          class="nav-item"
          :class="{ active: isToolActive(tool.basePath), [`nav-tone-${tool.tone}`]: isToolActive(tool.basePath) }"
        >
          <Icon :name="tool.icon" :size="17" />
          <span class="nav-tool-stack">
            <span class="nav-tool-code">{{ tool.code }}</span>
            <span class="nav-tool-name">{{ tool.name }}</span>
          </span>
          <span v-if="tool.badge && alertCount > 0" class="nav-badge">{{ alertCount > 99 ? '99+' : alertCount }}</span>
        </RouterLink>

        <div class="nav-label">System</div>
        <RouterLink to="/endpoints" class="nav-item" :class="{ active: isPathActive('/endpoints') }">
          <Icon name="servers" :size="17" />
          <span>Endpoints</span>
        </RouterLink>
        <RouterLink to="/tasks" class="nav-item" :class="{ active: isPathActive('/tasks') }">
          <Icon name="activity" :size="17" />
          <span>Tasks</span>
          <span
            v-if="taskBadgeCount > 0"
            class="nav-badge"
            :class="{ 'nav-badge-info': taskActiveCount > 0 && taskFailedCount === 0 }"
            :title="taskActiveCount > 0 ? `${taskActiveCount} active/pending task(s)` : `${taskFailedCount} failed task(s)`"
          >
            {{ taskBadgeCount > 99 ? '99+' : taskBadgeCount }}
          </span>
        </RouterLink>
        <RouterLink to="/settings" class="nav-item" :class="{ active: isPathActive('/settings') }">
          <Icon name="settings" :size="17" />
          <span>Settings</span>
        </RouterLink>
      </nav>

      <div class="sidebar-foot">
        <div class="agent-status">
          <span class="live-dot" :class="{ off: !live.connected }"></span>
          <span>{{ live.connected ? 'Live' : 'Reconnecting…' }}</span>
          <span class="sidebar-ver">v{{ healthInfo?.version || '0.1.0' }}</span>
        </div>
      </div>
    </aside>

    <div class="main">
      <header class="topbar">
        <button
          class="btn btn-icon sidebar-toggle-btn"
          :title="collapsed ? 'Open sidebar' : 'Close sidebar'"
          :aria-label="collapsed ? 'Open sidebar' : 'Close sidebar'"
          @click="toggleSidebar"
        >
          <Icon name="panelLeft" :size="17" />
        </button>
        <div class="topbar-title">{{ title }}</div>
        <div class="topbar-right">
          <button
            class="btn btn-icon theme-toggle"
            :title="theme.mode === 'light' ? 'Switch to dark mode' : 'Switch to light mode'"
            :aria-label="theme.mode === 'light' ? 'Switch to dark mode' : 'Switch to light mode'"
            @click="toggleTheme"
          >
            <Icon :name="theme.mode === 'light' ? 'moon' : 'sun'" :size="16" />
          </button>
          <div class="user-pill">
            <div class="avatar">{{ initials(session.user?.username || 'O') }}</div>
            <span class="username">{{ session.user?.username || 'operator' }}</span>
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
