<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import { RouterLink, useRoute, useRouter } from 'vue-router'
import Icon from '../components/Icon.vue'
import Modal from '../components/Modal.vue'
import SeverityBadge from '../components/SeverityBadge.vue'
import PhoenixChart from '../components/PhoenixChart.vue'
import StatCard from '../components/StatCard.vue'
import { api } from '../api'
import { toast } from '../toast'
import { onLive } from '../live'
import { canOperate, isAdmin } from '../session'
import { baseOption, lineSeries, timeAxis, valueAxis, tooltipTimeFormatter, COLORS } from '../charts'
import {
  fmtPct, fmtW, fmtTemp, fmtTime, fmtDateTime, relative, initials, fmtBytes, fmtBps, fmtDuration, money,
} from '../utils'
import type { Agent, Alert, LogEntry, MetricPoint } from '../types'

const route = useRoute()
const router = useRouter()
const id = computed(() => String(route.params.id))
const agent = ref<Agent | null>(null)
const points = ref<MetricPoint[]>([])
const logs = ref<LogEntry[]>([])
const alerts = ref<Alert[]>([])
const hours = ref(24)
const tab = ref<'telemetry' | 'logs' | 'alerts'>('telemetry')
const loading = ref(true)
const loadingLogs = ref(false)
const error = ref('')
const showEdit = ref(false)
const editName = ref('')
const editTags = ref('')
const editNotes = ref('')
const operator = computed(() => canOperate())
const admin = computed(() => isAdmin())
let offLive: (() => void) | undefined
let timer: number | undefined

const bucket = computed(() => {
  const span = hours.value * 3_600_000
  return Math.max(60_000, Math.round(span / 240))
})

async function loadAgent() {
  try {
    agent.value = await api<Agent>(`/agents/${id.value}`)
  } catch (e: any) {
    error.value = e?.message || 'Agent not found'
  }
}

async function loadMetrics() {
  try {
    const res = await api<{ points: MetricPoint[] }>(
      `/agents/${id.value}/metrics?hours=${hours.value}&bucket_ms=${bucket.value}&limit=1200`,
    )
    points.value = res.points || []
  } catch (e: any) {
    toast(e?.message || 'Failed to load telemetry', 'error')
  }
}

async function loadLogs() {
  loadingLogs.value = true
  try {
    const res = await api<{ logs: LogEntry[] }>(`/agents/${id.value}/logs?page_size=40`)
    logs.value = res.logs || []
  } catch {
    /* ignore */
  } finally {
    loadingLogs.value = false
  }
}

async function loadAlerts() {
  try {
    const res = await api<{ alerts: Alert[] }>(`/alerts?agent_id=${id.value}&limit=40`)
    alerts.value = res.alerts || []
  } catch {
    /* ignore */
  }
}

async function loadAll() {
  loading.value = true
  error.value = ''
  await loadAgent()
  if (!error.value) await Promise.all([loadMetrics(), loadLogs(), loadAlerts()])
  loading.value = false
}

function setHours(h: number) {
  hours.value = h
  loadMetrics()
}

function scheduleReload() {
  clearTimeout(timer)
  timer = window.setTimeout(() => {
    loadAgent()
    loadMetrics()
  }, 1200)
}

const span = computed(() => hours.value * 3_600_000)

const powerOption = computed(() => ({
  ...baseOption(),
  tooltip: { ...baseOption().tooltip, formatter: tooltipTimeFormatter([{ valueFormatter: fmtW }, { valueFormatter: fmtW }, { valueFormatter: fmtW }]) },
  xAxis: timeAxis(span.value),
  yAxis: valueAxis('Watts', (v: number) => `${v}W`),
  series: [
    lineSeries('System', points.value.map((p) => [p.ts, p.system_power_w]), COLORS.teal, true),
    lineSeries('CPU', points.value.map((p) => [p.ts, p.cpu_power_w]), COLORS.ice),
    lineSeries('GPU', points.value.map((p) => [p.ts, p.gpu_power_w]), COLORS.security),
  ],
}))

const usageOption = computed(() => ({
  ...baseOption(),
  tooltip: { ...baseOption().tooltip, formatter: tooltipTimeFormatter([{ valueFormatter: fmtPct }, { valueFormatter: fmtPct }, { valueFormatter: fmtPct }]) },
  xAxis: timeAxis(span.value),
  yAxis: valueAxis('%', (v: number) => `${v}%`),
  series: [
    lineSeries('CPU', points.value.map((p) => [p.ts, p.cpu_pct]), COLORS.teal, true),
    lineSeries('Memory', points.value.map((p) => [p.ts, p.mem_pct]), COLORS.violet, true),
    lineSeries('GPU', points.value.map((p) => [p.ts, p.gpu_pct]), COLORS.security),
  ],
}))

const thermalOption = computed(() => ({
  ...baseOption(),
  grid: { left: 38, right: 16, top: 34, bottom: 26 },
  tooltip: { ...baseOption().tooltip, formatter: tooltipTimeFormatter([{ valueFormatter: fmtTemp }, { valueFormatter: fmtTemp }]) },
  xAxis: timeAxis(span.value),
  yAxis: valueAxis('°C', (v: number) => `${v}°`),
  series: [
    lineSeries('CPU', points.value.map((p) => [p.ts, p.cpu_temp_c]), COLORS.warn, true),
    lineSeries('GPU', points.value.map((p) => [p.ts, p.gpu_temp_c]), COLORS.crit, true),
  ],
}))

const networkOption = computed(() => ({
  ...baseOption(),
  tooltip: { ...baseOption().tooltip, formatter: tooltipTimeFormatter([{ valueFormatter: fmtBps }, { valueFormatter: fmtBps }]) },
  xAxis: timeAxis(span.value),
  yAxis: valueAxis('Bytes/s', (v: number) => fmtBytes(v, 0)),
  series: [
    lineSeries('Download', points.value.map((p) => [p.ts, p.net_rx_bps]), COLORS.info, true),
    lineSeries('Upload', points.value.map((p) => [p.ts, p.net_tx_bps]), COLORS.good, true),
  ],
}))

const hasFps = computed(() => points.value.some((p) => p.fps_avg !== null))

const latest = computed(() => points.value[points.value.length - 1] || null)

function openEdit() {
  if (!agent.value) return
  editName.value = agent.value.name
  editTags.value = agent.value.tags.join(', ')
  editNotes.value = agent.value.notes || ''
  showEdit.value = true
}

async function saveEdit() {
  try {
    await api(`/agents/${id.value}`, {
      method: 'PATCH',
      body: {
        name: editName.value.trim(),
        notes: editNotes.value,
        tags: editTags.value.split(',').map((t) => t.trim()).filter(Boolean),
      },
    })
    toast('Agent updated')
    showEdit.value = false
    loadAgent()
  } catch (e: any) {
    toast(e?.message || 'Update failed', 'error')
  }
}

async function pushUpdate() {
  try {
    await api(`/agents/${id.value}/push-update`, { method: 'POST' })
    toast('Update queued for next check-in')
    loadAgent()
  } catch (e: any) {
    toast(e?.message || 'Failed to queue update', 'error')
  }
}

async function toggleDisabled() {
  if (!agent.value) return
  try {
    await api(`/agents/${id.value}`, { method: 'PATCH', body: { disabled: !agent.value.disabled } })
    toast(agent.value.disabled ? 'Agent enabled' : 'Agent disabled')
    loadAgent()
  } catch (e: any) {
    toast(e?.message || 'Update failed', 'error')
  }
}

async function removeAgent() {
  if (!agent.value) return
  if (!confirm(`Delete ${agent.value.name} and all of its telemetry? This cannot be undone.`)) return
  try {
    await api(`/agents/${id.value}`, { method: 'DELETE' })
    toast('Agent deleted')
    router.push('/agents')
  } catch (e: any) {
    toast(e?.message || 'Delete failed', 'error')
  }
}

watch(tab, (value) => {
  if (value === 'logs' && !logs.value.length) loadLogs()
  if (value === 'alerts' && !alerts.value.length) loadAlerts()
})

onMounted(() => {
  loadAll()
  offLive = onLive((event) => {
    if (event.agent_id === id.value || event.type === 'alert_updated') scheduleReload()
  })
})

onBeforeUnmount(() => {
  offLive?.()
  clearTimeout(timer)
})
</script>

<template>
  <div>
    <div class="page-head">
      <div>
        <div class="inline" style="gap: 8px; margin-bottom: 6px">
          <RouterLink to="/agents" class="faint" style="font-size: 12px">← All agents</RouterLink>
        </div>
        <h1 class="page-title">{{ agent?.name || 'Agent' }}</h1>
        <p class="page-sub">
          {{ agent?.hostname }} · {{ agent?.os }} / {{ agent?.arch }} · v{{ agent?.version }}
          <span v-if="agent" class="faint"> · enrolled {{ fmtDateTime(agent.enrolled_at) }}</span>
        </p>
      </div>
      <div class="page-actions">
        <div class="range-pills">
          <button v-for="r in [{ h: 1, l: '1H' }, { h: 6, l: '6H' }, { h: 24, l: '24H' }, { h: 168, l: '7D' }, { h: 720, l: '30D' }]" :key="r.h" class="range-pill" :class="{ active: hours === r.h }" @click="setHours(r.h)">{{ r.l }}</button>
        </div>
        <button v-if="operator" class="btn" @click="openEdit"><Icon name="edit" :size="15" /> Edit</button>
        <button v-if="admin" class="btn" @click="pushUpdate"><Icon name="upload" :size="15" /> Push update</button>
        <button v-if="admin" class="btn btn-icon btn-danger" title="Delete agent" @click="removeAgent"><Icon name="trash" :size="15" /></button>
      </div>
    </div>

    <div v-if="error" class="card" style="padding: 18px; border-color: rgba(255,107,112,.35); margin-bottom: 16px">
      <div class="inline" style="color: var(--crit)"><Icon name="alert" :size="16" /> {{ error }}</div>
    </div>

    <div v-if="loading" class="loading-page"><span class="spinner" style="width: 26px; height: 26px"></span> Loading agent…</div>

    <template v-else-if="agent">
      <div class="grid cols-6 mb">
        <StatCard label="Status" :value="agent.disabled ? 'Disabled' : agent.online ? 'Online' : 'Offline'" :icon="agent.online ? 'activity' : 'clock'" :tone="agent.online ? 'good' : 'warn'" :hint="`Seen ${relative(agent.last_seen)}`" />
        <StatCard label="CPU" :value="fmtPct(latest?.cpu_pct ?? agent.cpu_pct)" icon="cpu" :hint="`Memory ${fmtPct(latest?.mem_pct ?? agent.mem_pct)}`" />
        <StatCard label="Power" :value="fmtW(latest?.system_power_w ?? agent.system_power_w)" icon="bolt" tone="warn" :hint="`CPU ${fmtW(latest?.cpu_power_w)} / GPU ${fmtW(latest?.gpu_power_w)}`" />
        <StatCard label="Temperature" :value="fmtTemp(latest?.cpu_temp_c ?? agent.cpu_temp_c)" icon="temp" :hint="`GPU ${fmtTemp(latest?.gpu_temp_c ?? agent.gpu_temp_c)}`" />
        <StatCard label="Network" :value="fmtBps((latest?.net_rx_bps ?? 0) + (latest?.net_tx_bps ?? 0))" icon="network" :hint="`↓ ${fmtBps(latest?.net_rx_bps)} · ↑ ${fmtBps(latest?.net_tx_bps)}`" />
        <StatCard label="Uptime" :value="fmtDuration(agent.uptime_s)" icon="clock" :hint="`${agent.stats?.metrics?.toLocaleString() || 0} samples stored`" />
      </div>

      <div class="grid cols-4 mb">
        <div class="card" style="padding: 14px 16px"><div class="label">Tags</div><div class="inline wrap mt-sm"><span v-for="t in agent.tags" :key="t" class="chip">{{ t }}</span><span v-if="!agent.tags.length" class="faint" style="font-size: 12px">No tags</span></div></div>
        <div class="card" style="padding: 14px 16px"><div class="label">Disk</div><div class="mt-sm" style="font-size: 13px">{{ fmtBytes(agent.disk_used) }} of {{ fmtBytes(agent.disk_total) }}</div><div class="progress mt-sm"><div :style="{ width: Math.min(100, agent.disk_pct || 0) + '%' }"></div></div></div>
        <div class="card" style="padding: 14px 16px"><div class="label">Gaming telemetry</div><div class="mt-sm" style="font-size: 13px">{{ latest?.fps_avg ? `${latest.fps_avg.toFixed(0)} fps avg · ${latest.fps_low1?.toFixed(0)} 1% low` : 'No FPS overlay data' }}</div><div class="faint" style="font-size: 11px; margin-top: 3px">Windows/Linux overlay file optional</div></div>
        <div class="card" style="padding: 14px 16px"><div class="label">Open alerts / logs</div><div class="mt-sm" style="font-size: 13px">{{ agent.stats?.open_alerts || 0 }} alerts · {{ agent.stats?.logs?.toLocaleString() || 0 }} log events</div><div class="faint" style="font-size: 11px; margin-top: 3px">Security and error intelligence</div></div>
      </div>

      <div class="tabs">
        <button class="tab" :class="{ active: tab === 'telemetry' }" @click="tab = 'telemetry'">Telemetry</button>
        <button class="tab" :class="{ active: tab === 'logs' }" @click="tab = 'logs'">Logs <span class="faint">({{ agent.stats?.logs || 0 }})</span></button>
        <button class="tab" :class="{ active: tab === 'alerts' }" @click="tab = 'alerts'">Alerts <span class="faint">({{ agent.stats?.open_alerts || 0 }})</span></button>
      </div>

      <div v-if="tab === 'telemetry'">
        <div class="grid cols-3 mb">
          <div class="card span-2">
            <div class="card-head"><div><h3 class="card-title">Power draw</h3><p class="card-sub">Whole system, CPU and GPU wattage</p></div></div>
            <div class="card-body"><PhoenixChart :option="powerOption" height="300px" /></div>
          </div>
          <div class="card">
            <div class="card-head"><div><h3 class="card-title">Thermals</h3><p class="card-sub">CPU and GPU temperatures</p></div></div>
            <div class="card-body"><PhoenixChart :option="thermalOption" height="300px" /></div>
          </div>
        </div>
        <div class="grid cols-2 mb">
          <div class="card">
            <div class="card-head"><div><h3 class="card-title">Resource utilisation</h3><p class="card-sub">CPU, memory and GPU load</p></div></div>
            <div class="card-body"><PhoenixChart :option="usageOption" height="264px" /></div>
          </div>
          <div class="card">
            <div class="card-head"><div><h3 class="card-title">Network throughput</h3><p class="card-sub">Receive and transmit rates</p></div></div>
            <div class="card-body"><PhoenixChart :option="networkOption" height="264px" /></div>
          </div>
        </div>
        <div v-if="hasFps" class="card">
          <div class="card-head"><div><h3 class="card-title">Frame rate</h3><p class="card-sub">Average FPS during gaming sessions</p></div></div>
          <div class="card-body">
            <PhoenixChart :option="{ ...baseOption(), tooltip: { ...baseOption().tooltip, formatter: tooltipTimeFormatter([{ valueFormatter: (v: number) => `${v.toFixed(1)} fps` }]) }, xAxis: timeAxis(span), yAxis: valueAxis('FPS', (v: number) => `${v}`), series: [lineSeries('FPS avg', points.map((p) => [p.ts, p.fps_avg]), COLORS.good, true)] }" height="240px" />
          </div>
        </div>
      </div>

      <div v-else-if="tab === 'logs'" class="card flush">
        <div class="card-head" style="padding-bottom: 14px">
          <div><h3 class="card-title">Recent log events</h3><p class="card-sub">Security, error and warning entries from this endpoint</p></div>
          <div class="card-actions"><button class="btn btn-sm" @click="loadLogs"><Icon name="refresh" :size="14" /> Refresh</button><RouterLink :to="`/logs?agent_id=${agent.id}`" class="btn btn-sm">Log explorer <Icon name="external" :size="13" /></RouterLink></div>
        </div>
        <div v-if="loadingLogs" class="empty"><span class="spinner"></span> Loading logs…</div>
        <div v-else-if="!logs.length" class="empty"><Icon name="terminal" /> No log events recorded yet.</div>
        <div v-else class="feed">
          <div v-for="log in logs" :key="log.id" class="feed-item">
            <div class="feed-icon" :class="log.severity"><Icon name="terminal" :size="14" /></div>
            <div class="feed-main">
              <div class="feed-title" style="font-family: var(--mono); font-size: 12px">{{ log.message }}</div>
              <div class="feed-meta"><SeverityBadge :severity="log.severity" /><span>{{ log.category }} / {{ log.source }}</span><span>· {{ fmtDateTime(log.ts) }}</span></div>
            </div>
          </div>
        </div>
      </div>

      <div v-else class="card flush">
        <div class="card-head" style="padding-bottom: 14px"><div><h3 class="card-title">Agent alerts</h3><p class="card-sub">Open and historical alerts for this endpoint</p></div><div class="card-actions"><button class="btn btn-sm" @click="loadAlerts"><Icon name="refresh" :size="14" /> Refresh</button><RouterLink to="/alerts" class="btn btn-sm">All alerts <Icon name="external" :size="13" /></RouterLink></div></div>
        <div v-if="!alerts.length" class="empty"><Icon name="shield" /> No alerts for this agent.</div>
        <div v-else class="feed">
          <div v-for="a in alerts" :key="a.id" class="feed-item">
            <div class="feed-icon" :class="a.severity"><Icon :name="a.severity === 'security' ? 'shield' : 'alert'" :size="14" /></div>
            <div class="feed-main">
              <div class="feed-title">{{ a.title }}</div>
              <div class="feed-desc">{{ a.message }}</div>
              <div class="feed-meta"><SeverityBadge :severity="a.severity" /><span class="badge" :class="`badge-${a.status}`">{{ a.status }}</span><span>{{ fmtDateTime(a.created_at) }}</span></div>
              <div v-if="a.status === 'resolved' && (a.resolution_note || a.resolved_by)" class="auth-note resolve-note">
                <Icon name="check" :size="13" />
                <span><strong>Resolved</strong> by {{ a.resolved_by || 'operator' }}<template v-if="a.resolution_note"> — {{ a.resolution_note }}</template></span>
              </div>
            </div>
          </div>
        </div>
      </div>
    </template>

    <Modal :open="showEdit" title="Edit agent" subtitle="Rename the endpoint, add tags or notes." @close="showEdit = false">
      <div class="form-grid">
        <div class="field"><label class="label">Display name</label><input v-model="editName" class="input" maxlength="100" /></div>
        <div class="field"><label class="label">Tags (comma separated)</label><input v-model="editTags" class="input" placeholder="office, workstation, lab" /></div>
        <div class="field"><label class="label">Notes</label><textarea v-model="editNotes" class="input" rows="4" placeholder="Asset owner, location, hardware details…"></textarea></div>
        <div class="inline between">
          <button class="btn" :class="agent?.disabled ? '' : 'btn-danger'" @click="toggleDisabled">{{ agent?.disabled ? 'Enable agent' : 'Disable agent' }}</button>
          <span class="faint" style="font-size: 11.5px">Disabled agents stop ingesting data.</span>
        </div>
      </div>
      <template #footer><button class="btn" @click="showEdit = false">Cancel</button><button class="btn btn-primary" @click="saveEdit">Save changes</button></template>
    </Modal>
  </div>
</template>
