<script setup lang="ts">
import { onBeforeUnmount, onMounted, ref } from 'vue'
import { RouterLink } from 'vue-router'
import Icon from '../components/Icon.vue'
import StatCard from '../components/StatCard.vue'
import SeverityBadge from '../components/SeverityBadge.vue'
import { api } from '../api'
import { onLive } from '../live'
import { PLATFORM_TOOLS } from '../tools'
import { fmtNumber, fmtPct, fmtTemp, fmtW, initials, relative } from '../utils'

interface HubDashboard {
  summary: {
    cpu_pct: number | null
    system_power_w: number | null
    energy_kwh: number
    agents_online: number
    agents_total: number
    open_alerts: number
    security_events: number
  }
  alerts: Array<{
    id: string
    severity: string
    title: string
    message: string
    status: string
    created_at: number
    agent_name: string | null
  }>
  top_agents: Array<{
    id: string
    name: string
    hostname: string
    os: string
    online: boolean
    cpu_pct: number | null
    cpu_temp_c: number | null
    system_power_w: number | null
  }>
}

const data = ref<HubDashboard | null>(null)
const loading = ref(true)
let offLive: (() => void) | undefined
let debounce: number | undefined

async function load(quiet = false) {
  if (!quiet) loading.value = true
  try {
    data.value = await api<HubDashboard>('/dashboard?hours=24')
  } catch {
    /* ignore */
  } finally {
    loading.value = false
  }
}

function scheduleRefresh() {
  clearTimeout(debounce)
  debounce = window.setTimeout(() => load(true), 1500)
}

onMounted(() => {
  load()
  offLive = onLive((event) => {
    if (['metrics', 'alert', 'log', 'agent_seen', 'agent_enrolled', 'alert_updated'].includes(event.type)) {
      scheduleRefresh()
    }
  })
})

onBeforeUnmount(() => {
  offLive?.()
  clearTimeout(debounce)
})
</script>

<template>
  <div>
    <div class="page-head">
      <div>
        <h1 class="page-title">openendpoint</h1>
        <p class="page-sub">endpoint cybersecurity — select a tool below.</p>
      </div>
      <div class="page-actions">
        <button class="btn" @click="load(true)"><Icon name="refresh" :size="15" /> Refresh</button>
        <RouterLink to="/endpoints" class="btn btn-primary">
          <Icon name="servers" :size="15" /> Endpoints
        </RouterLink>
      </div>
    </div>

    <div v-if="loading" class="loading-page">
      <span class="spinner" style="width: 24px; height: 24px"></span> Loading…
    </div>

    <template v-else-if="data">
      <div class="grid cols-4 mb">
        <StatCard
          label="Endpoints online"
          :value="`${data.summary.agents_online} / ${data.summary.agents_total}`"
          icon="servers"
          tone="good"
        />
        <StatCard
          label="CPU average"
          :value="fmtPct(data.summary.cpu_pct)"
          icon="cpu"
          :hint="`${fmtW(data.summary.system_power_w)} avg power`"
        />
        <StatCard
          label="Security events (24h)"
          :value="fmtNumber(data.summary.security_events)"
          icon="terminal"
          tone="security"
        />
        <StatCard
          label="Open alerts"
          :value="fmtNumber(data.summary.open_alerts)"
          icon="bell"
          :tone="data.summary.open_alerts > 0 ? 'crit' : 'good'"
        />
      </div>

      <div class="tool-grid mb">
        <RouterLink
          v-for="tool in PLATFORM_TOOLS"
          :key="tool.id"
          :to="tool.basePath"
          class="tool-card"
          :class="`tone-${tool.tone}`"
        >
          <div class="tool-card-top">
            <div class="tool-icon-box" :class="`tone-${tool.tone}`">
              <Icon :name="tool.icon" :size="20" />
            </div>
            <span class="tool-code-chip" :class="`tone-${tool.tone}`">{{ tool.code }}</span>
          </div>
          <h3 class="tool-card-title">{{ tool.name }}</h3>
          <p class="tool-card-desc">{{ tool.description }}</p>
          <div class="tool-card-open">
            <span>Open {{ tool.code }}</span>
            <Icon name="arrowRight" :size="15" />
          </div>
        </RouterLink>
      </div>

      <div class="grid cols-2">
        <div class="card">
          <div class="card-head">
            <div>
              <h3 class="card-title">Endpoints</h3>
              <p class="card-sub">Recently active computers</p>
            </div>
            <RouterLink to="/endpoints" class="card-actions faint" style="font-size: 12px">All →</RouterLink>
          </div>
          <div class="card-body" style="padding-top: 10px">
            <div v-if="!data.top_agents.length" class="empty">
              <Icon name="servers" />
              <div>No endpoints enrolled yet.</div>
              <RouterLink to="/endpoints" class="btn btn-primary btn-sm mt-sm">Deploy endpoint</RouterLink>
            </div>
            <div
              v-for="a in data.top_agents.slice(0, 5)"
              :key="a.id"
              class="between"
              style="padding: 9px 0; border-bottom: 1px solid var(--row-line)"
            >
              <RouterLink :to="`/endpoints/${a.id}`" class="agent-cell" style="min-width: 0">
                <div class="agent-avatar">{{ initials(a.name) }}</div>
                <div style="min-width: 0">
                  <div class="cell-main truncate">{{ a.name }}</div>
                  <div class="cell-sub">
                    <span class="status-dot" :class="{ online: a.online }"></span>
                    {{ a.online ? 'online' : 'offline' }} · {{ fmtPct(a.cpu_pct) }} CPU
                  </div>
                </div>
              </RouterLink>
              <div class="right">
                <div class="mono" style="font-weight: 700">{{ fmtW(a.system_power_w) }}</div>
                <div class="cell-sub">{{ fmtTemp(a.cpu_temp_c) }}</div>
              </div>
            </div>
          </div>
        </div>

        <div class="card">
          <div class="card-head">
            <div>
              <h3 class="card-title">Recent Alerts</h3>
              <p class="card-sub">Latest notifications</p>
            </div>
            <RouterLink to="/tools/alerting" class="card-actions faint" style="font-size: 12px">All →</RouterLink>
          </div>
          <div class="feed" style="max-height: 320px; overflow: auto">
            <div v-if="!data.alerts.length" class="empty"><Icon name="shield" /> No alerts.</div>
            <RouterLink v-for="alert in data.alerts.slice(0, 5)" :key="alert.id" to="/tools/alerting" class="feed-item">
              <div class="feed-icon" :class="alert.severity">
                <Icon :name="alert.severity === 'security' ? 'shield' : 'alert'" :size="14" />
              </div>
              <div class="feed-main">
                <div class="feed-title">{{ alert.title }}</div>
                <div class="feed-meta">
                  <SeverityBadge :severity="alert.severity" />
                  <span>{{ alert.agent_name || 'System' }}</span>
                  <span>·</span>
                  <span>{{ relative(alert.created_at) }}</span>
                </div>
              </div>
            </RouterLink>
          </div>
        </div>
      </div>
    </template>
  </div>
</template>
