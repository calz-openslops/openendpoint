<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref } from 'vue'
import { RouterLink } from 'vue-router'
import StatCard from '../components/StatCard.vue'
import PhoenixChart from '../components/PhoenixChart.vue'
import SeverityBadge from '../components/SeverityBadge.vue'
import Icon from '../components/Icon.vue'
import { api } from '../api'
import { onLive } from '../live'
import { baseOption, lineSeries, timeAxis, valueAxis, tooltipTimeFormatter, COLORS } from '../charts'
import {
  fmtNumber, fmtPct, fmtW, fmtEnergy, money, fmtTime, relative, fmtTemp, fmtBytes, fmtBps, initials,
} from '../utils'
import type { Agent } from '../types'

interface SeriesPoint {
  ts: number
  cpu_pct: number | null
  mem_pct: number | null
  cpu_temp_c: number | null
  gpu_temp_c: number | null
  gpu_pct: number | null
  cpu_power_w: number | null
  gpu_power_w: number | null
  system_power_w: number | null
  net_rx_bps: number | null
  net_tx_bps: number | null
  fps_avg: number | null
}

interface DashboardData {
  range: { from: number; to: number }
  summary: {
    cpu_pct: number | null
    mem_pct: number | null
    system_power_w: number | null
    cpu_temp_max: number | null
    gpu_temp_max: number | null
    samples: number
    energy_kwh: number
    cost: number
    currency: string
    electricity_rate: number
    agents_online: number
    agents_total: number
    open_alerts: number
    security_events: number
  }
  series: SeriesPoint[]
  alerts: Array<{ id: string; severity: string; title: string; message: string; status: string; created_at: number; agent_name: string | null }>
  threats: Array<{ id: number; ts: number; severity: string; category: string; source: string; message: string; agent_name: string | null }>
  top_agents: Array<{ id: string; name: string; hostname: string; os: string; online: boolean; cpu_pct: number | null; mem_pct: number | null; cpu_temp_c: number | null; gpu_temp_c: number | null; system_power_w: number | null }>
}

const data = ref<DashboardData | null>(null)
const agents = ref<Agent[]>([])
const range = ref(24)
const agentFilter = ref('')
const loading = ref(true)
const refreshing = ref(false)
const error = ref('')
const updatedAt = ref(0)
const selectedAgent = computed(() => agents.value.find((a) => a.id === agentFilter.value))
let liveOff: (() => void) | undefined
let debounce: number | undefined

async function load(quiet = false) {
  if (!quiet) loading.value = true
  else refreshing.value = true
  error.value = ''
  try {
    const query = new URLSearchParams({ hours: String(range.value) })
    if (agentFilter.value) query.set('agent_id', agentFilter.value)
    const [dash, fleet] = await Promise.all([
      api<DashboardData>(`/dashboard?${query.toString()}`),
      api<{ agents: Agent[] }>('/agents'),
    ])
    data.value = dash
    agents.value = fleet.agents
    updatedAt.value = Date.now()
  } catch (e: any) {
    error.value = e?.message || 'Could not load dashboard'
  } finally {
    loading.value = false
    refreshing.value = false
  }
}

function setRange(hours: number) {
  range.value = hours
  load(true)
}

function scheduleRefresh() {
  clearTimeout(debounce)
  debounce = window.setTimeout(() => load(true), 1200)
}

const powerOption = computed(() => {
  const s = data.value?.series || []
  const axis = timeAxis((data.value?.range.to || 0) - (data.value?.range.from || 0))
  return {
    ...baseOption(),
    tooltip: { ...baseOption().tooltip, formatter: tooltipTimeFormatter([{ valueFormatter: fmtW }, { valueFormatter: fmtW }, { valueFormatter: fmtW }]) },
    xAxis: axis,
    yAxis: valueAxis('Watts', (v: number) => `${v}W`),
    series: [
      lineSeries('System', s.map((p) => [p.ts, p.system_power_w]), COLORS.teal, true),
      lineSeries('CPU', s.map((p) => [p.ts, p.cpu_power_w]), COLORS.ice),
      lineSeries('GPU', s.map((p) => [p.ts, p.gpu_power_w]), COLORS.security),
    ],
  }
})

const resourceOption = computed(() => {
  const s = data.value?.series || []
  return {
    ...baseOption(),
    tooltip: { ...baseOption().tooltip, formatter: tooltipTimeFormatter([{ valueFormatter: fmtPct }, { valueFormatter: fmtPct }, { valueFormatter: fmtPct }]) },
    xAxis: timeAxis((data.value?.range.to || 0) - (data.value?.range.from || 0)),
    yAxis: valueAxis('%', (v: number) => `${v}%`),
    series: [
      lineSeries('CPU', s.map((p) => [p.ts, p.cpu_pct]), COLORS.teal, true),
      lineSeries('Memory', s.map((p) => [p.ts, p.mem_pct]), COLORS.violet, true),
      lineSeries('GPU', s.map((p) => [p.ts, p.gpu_pct]), COLORS.security),
    ],
  }
})

const thermalOption = computed(() => {
  const s = data.value?.series || []
  return {
    ...baseOption(),
    grid: { left: 38, right: 16, top: 34, bottom: 26 },
    tooltip: { ...baseOption().tooltip, formatter: tooltipTimeFormatter([{ valueFormatter: fmtTemp }, { valueFormatter: fmtTemp }]) },
    xAxis: timeAxis((data.value?.range.to || 0) - (data.value?.range.from || 0)),
    yAxis: valueAxis('°C', (v: number) => `${v}°`),
    series: [
      lineSeries('CPU', s.map((p) => [p.ts, p.cpu_temp_c]), COLORS.warn, true),
      lineSeries('GPU', s.map((p) => [p.ts, p.gpu_temp_c]), COLORS.crit, true),
    ],
  }
})

function nameOfAgent(id: string | null) {
  return agents.value.find((a) => a.id === id)?.name || 'Unknown agent'
}

onMounted(() => {
  load()
  liveOff = onLive((event) => {
    if (['metrics', 'alert', 'log', 'agent_seen', 'agent_enrolled'].includes(event.type)) scheduleRefresh()
  })
})

onBeforeUnmount(() => {
  liveOff?.()
  clearTimeout(debounce)
})

function tempClass(value: number | null) {
  if (value === null) return ''
  return value >= 85 ? 'hot' : value >= 70 ? 'warm' : ''
}
</script>

<template>
  <div>
    <div class="page-head">
      <div>
        <h1 class="page-title">Fleet overview</h1>
        <p class="page-sub">
          {{ selectedAgent ? `${selectedAgent.name} · ${selectedAgent.hostname}` : 'All enrolled machines' }}
          <span v-if="updatedAt" class="faint"> · updated {{ relative(updatedAt) }}</span>
        </p>
      </div>
      <div class="page-actions">
        <div class="range-pills">
          <button v-for="r in [{ h: 1, l: '1H' }, { h: 6, l: '6H' }, { h: 24, l: '24H' }, { h: 168, l: '7D' }, { h: 720, l: '30D' }]" :key="r.h" class="range-pill" :class="{ active: range === r.h }" @click="setRange(r.h)">{{ r.l }}</button>
        </div>
        <select v-model="agentFilter" class="select" style="min-width: 190px" @change="load(true)">
          <option value="">All agents</option>
          <option v-for="a in agents" :key="a.id" :value="a.id">{{ a.name }}{{ a.online ? '' : ' · offline' }}</option>
        </select>
        <button class="btn btn-icon" :disabled="refreshing" title="Refresh" @click="load(true)">
          <Icon name="refresh" :size="16" :class="refreshing ? 'spinner' : ''" />
        </button>
      </div>
    </div>

    <div v-if="error" class="card" style="padding: 18px; border-color: rgba(255,107,112,.35); margin-bottom: 16px">
      <div class="inline" style="color: var(--crit)"><Icon name="alert" :size="16" /> {{ error }}</div>
    </div>

    <div v-if="loading" class="loading-page"><span class="spinner" style="width: 26px; height: 26px"></span> Loading telemetry…</div>

    <template v-else-if="data">
      <div class="grid cols-6 mb">
        <StatCard label="Agents online" :value="`${data.summary.agents_online} / ${data.summary.agents_total}`" icon="servers" tone="good" :hint="`${data.summary.samples.toLocaleString()} samples in range`" />
        <StatCard label="CPU load" :value="fmtPct(data.summary.cpu_pct)" icon="cpu" :hint="`Memory ${fmtPct(data.summary.mem_pct)}`" />
        <StatCard label="System power" :value="fmtW(data.summary.system_power_w)" icon="bolt" tone="warn" hint="Range average" />
        <StatCard label="Energy" :value="fmtEnergy(data.summary.energy_kwh)" icon="power" :hint="`${money(data.summary.cost, data.summary.currency)} at ${data.summary.electricity_rate}/${data.summary.currency === 'USD' ? 'kWh' : 'kWh'}`" />
        <StatCard label="Security events" :value="fmtNumber(data.summary.security_events)" icon="shield" tone="security" hint="Threats & critical logs" />
        <StatCard label="Open alerts" :value="fmtNumber(data.summary.open_alerts)" icon="bell" :tone="data.summary.open_alerts > 0 ? 'crit' : 'default'" hint="Awaiting triage" />
      </div>

      <div class="grid cols-3 mb">
        <div class="card span-2">
          <div class="card-head">
            <div>
              <h3 class="card-title">Power draw</h3>
              <p class="card-sub">CPU, GPU and estimated whole-system wattage</p>
            </div>
            <div class="card-actions">
              <span class="badge badge-neutral">{{ data.summary.electricity_rate }} / kWh</span>
            </div>
          </div>
          <div class="card-body"><PhoenixChart :option="powerOption" height="286px" /></div>
        </div>
        <div class="card">
          <div class="card-head">
            <div>
              <h3 class="card-title">Thermals</h3>
              <p class="card-sub">Package and GPU temperatures</p>
            </div>
          </div>
          <div class="card-body">
            <PhoenixChart :option="thermalOption" height="246px" />
            <div class="stat-line mt-sm">
              <div class="mini-stat"><div class="k">CPU peak</div><div class="v">{{ fmtTemp(data.summary.cpu_temp_max) }}</div></div>
              <div class="mini-stat"><div class="k">GPU peak</div><div class="v">{{ fmtTemp(data.summary.gpu_temp_max) }}</div></div>
              <div class="mini-stat"><div class="k">Rate</div><div class="v">{{ data.summary.electricity_rate }}</div></div>
            </div>
          </div>
        </div>
      </div>

      <div class="grid cols-3 mb">
        <div class="card span-2">
          <div class="card-head">
            <div>
              <h3 class="card-title">Resource utilisation</h3>
              <p class="card-sub">CPU, memory and GPU load</p>
            </div>
          </div>
          <div class="card-body"><PhoenixChart :option="resourceOption" height="260px" /></div>
        </div>
        <div class="card">
          <div class="card-head">
            <div>
              <h3 class="card-title">Top consumers</h3>
              <p class="card-sub">Current system wattage</p>
            </div>
            <RouterLink to="/agents" class="card-actions faint" style="font-size: 11px">All agents →</RouterLink>
          </div>
          <div class="card-body" style="padding-top: 10px">
            <div v-if="!data.top_agents.length" class="empty">No agents enrolled</div>
            <div v-for="a in data.top_agents" :key="a.id" class="between" style="padding: 10px 0; border-bottom: 1px solid rgba(185,228,232,.06)">
              <RouterLink :to="`/agents/${a.id}`" class="agent-cell" style="min-width: 0">
                <div class="agent-avatar">{{ initials(a.name) }}</div>
                <div style="min-width: 0">
                  <div class="cell-main truncate">{{ a.name }}</div>
                  <div class="cell-sub"><span class="status-dot" :class="{ online: a.online }"></span> {{ a.online ? 'online' : 'offline' }} · {{ fmtPct(a.cpu_pct) }} CPU</div>
                </div>
              </RouterLink>
              <div class="right">
                <div class="mono" style="font-weight: 700; color: var(--ice)">{{ fmtW(a.system_power_w) }}</div>
                <div class="cell-sub">{{ fmtTemp(a.cpu_temp_c) }}</div>
              </div>
            </div>
          </div>
        </div>
      </div>

      <div class="grid cols-3">
        <div class="card">
          <div class="card-head">
            <div>
              <h3 class="card-title">Live alerts</h3>
              <p class="card-sub">Threshold and threat events</p>
            </div>
            <RouterLink to="/alerts" class="card-actions faint" style="font-size: 11px">View all →</RouterLink>
          </div>
          <div class="feed" style="max-height: 380px; overflow: auto">
            <div v-if="!data.alerts.length" class="empty"><Icon name="shield" /> No alerts. All quiet.</div>
            <RouterLink v-for="alert in data.alerts" :key="alert.id" to="/alerts" class="feed-item">
              <div class="feed-icon" :class="alert.severity"><Icon :name="alert.severity === 'security' ? 'shield' : 'alert'" :size="14" /></div>
              <div class="feed-main">
                <div class="feed-title">{{ alert.title }}</div>
                <div class="feed-desc">{{ alert.message }}</div>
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

        <div class="card span-2">
          <div class="card-head">
            <div>
              <h3 class="card-title">Security &amp; error feed</h3>
              <p class="card-sub">Most recent suspicious or critical log events</p>
            </div>
            <RouterLink to="/logs" class="card-actions faint" style="font-size: 11px">Open log explorer →</RouterLink>
          </div>
          <div class="feed" style="max-height: 380px; overflow: auto">
            <div v-if="!data.threats.length" class="empty"><Icon name="terminal" /> No suspicious events recorded.</div>
            <div v-for="t in data.threats" :key="t.id" class="feed-item">
              <div class="feed-icon" :class="t.severity"><Icon name="terminal" :size="14" /></div>
              <div class="feed-main">
                <div class="feed-title" style="font-family: var(--mono); font-size: 11.8px">{{ t.message }}</div>
                <div class="feed-meta">
                  <SeverityBadge :severity="t.severity" />
                  <span>{{ t.agent_name || 'Unknown' }}</span>
                  <span>· {{ t.category }} / {{ t.source }}</span>
                  <span>· {{ fmtTime(t.ts) }}</span>
                </div>
              </div>
            </div>
          </div>
        </div>
      </div>

      <div v-if="!data.summary.agents_total" class="card mt">
        <div class="empty">
          <Icon name="servers" />
          <div style="font-size: 15px; color: var(--ice); font-weight: 600">No agents enrolled yet</div>
          <p style="max-width: 420px; margin: 8px auto 16px">Install the Phoenix agent on a PC or server to start streaming power, hardware and security telemetry.</p>
          <RouterLink to="/agents" class="btn btn-primary"><Icon name="plus" :size="15" /> Deploy an agent</RouterLink>
        </div>
      </div>
    </template>
  </div>
</template>
