<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import { RouterLink, useRoute, useRouter } from 'vue-router'
import Icon from '../components/Icon.vue'
import Modal from '../components/Modal.vue'
import SeverityBadge from '../components/SeverityBadge.vue'
import EndpointChart from '../components/EndpointChart.vue'
import StatCard from '../components/StatCard.vue'
import { api } from '../api'
import { toast } from '../toast'
import { confirmDialog } from '../confirm'
import { onLive } from '../live'
import { canOperate, isAdmin } from '../session'
import { baseOption, lineSeries, timeAxis, valueAxis, tooltipTimeFormatter, getPalette } from '../charts'
import { theme } from '../theme'
import {
  fmtPct, fmtW, fmtTemp, fmtDateTime, relative, fmtBytes, fmtBps, fmtDuration,
} from '../utils'
import type { Agent, Alert, HardwareHistoryItem, HardwarePart, LogEntry, MetricPoint } from '../types'

const route = useRoute()
const router = useRouter()
const id = computed(() => String(route.params.id))
const agent = ref<Agent | null>(null)
const points = ref<MetricPoint[]>([])
const logs = ref<LogEntry[]>([])
const alerts = ref<Alert[]>([])
const hwActive = ref<HardwarePart[]>([])
const hwPending = ref<HardwarePart[]>([])
const hwHistory = ref<HardwareHistoryItem[]>([])
const loadingHw = ref(false)
const editingNoteId = ref<number | null>(null)
const noteDraft = ref('')
const hours = ref(24)
const initialTab = (() => {
  const q = String(route.query.tab || '')
  if (['telemetry', 'history', 'logs', 'alerts'].includes(q)) {
    return q as 'telemetry' | 'history' | 'logs' | 'alerts'
  }
  return 'telemetry'
})()
const tab = ref<'telemetry' | 'history' | 'logs' | 'alerts'>(initialTab)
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
    error.value = e?.message || 'Endpoint not found'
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

async function loadHardwareHistory(quiet = false) {
  if (!quiet) loadingHw.value = true
  try {
    const res = await api<{
      active_parts: HardwarePart[]
      pending_changes: HardwarePart[]
      history: HardwareHistoryItem[]
    }>(`/agents/${id.value}/hardware-history`)
    hwActive.value = res.active_parts || []
    hwPending.value = res.pending_changes || []
    hwHistory.value = res.history || []
  } catch {
    /* ignore */
  } finally {
    loadingHw.value = false
  }
}

async function confirmPendingHw(part: HardwarePart) {
  const ok = await confirmDialog({
    title: 'Archive Hardware Change',
    message: `Archive "${part.part_label}" to permanent hardware history now?`,
    confirmText: 'Archive Now',
    tone: 'primary',
  })
  if (!ok) return
  try {
    await api(`/agents/${id.value}/hardware-history/pending/${part.id}/confirm`, { method: 'POST' })
    toast('Archived to hardware history')
    await loadHardwareHistory()
  } catch (e: any) {
    toast(e?.message || 'Archive failed', 'error')
  }
}

function startNoteEdit(item: HardwareHistoryItem) {
  editingNoteId.value = item.id
  noteDraft.value = item.note || ''
}

async function saveHistoryNote(item: HardwareHistoryItem) {
  try {
    await api(`/agents/${id.value}/hardware-history/${item.id}`, {
      method: 'PATCH',
      body: { note: noteDraft.value },
    })
    item.note = noteDraft.value.trim()
    editingNoteId.value = null
    toast('Note saved')
  } catch (e: any) {
    toast(e?.message || 'Failed to save note', 'error')
  }
}

function partTypeLabel(pt: string): string {
  if (pt === 'monitor') return 'Monitor'
  if (pt === 'cpu') return 'CPU'
  if (pt === 'gpu') return 'GPU'
  if (pt === 'ram') return 'RAM'
  if (pt === 'storage') return 'Storage'
  return pt
}

function hoursRemaining(missingSince: number | null): string {
  if (!missingSince) return '24h'
  const leftMs = Math.max(0, 24 * 3600 * 1000 - (Date.now() - missingSince))
  const hrs = Math.ceil(leftMs / 3600_000)
  return hrs <= 1 ? '< 1h' : `${hrs}h`
}

async function loadAll() {
  loading.value = true
  error.value = ''
  await loadAgent()
  if (!error.value) await Promise.all([loadMetrics(), loadLogs(), loadAlerts(), loadHardwareHistory()])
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

const powerOption = computed(() => {
  void theme.mode
  const c = getPalette()
  return {
    ...baseOption(),
    tooltip: { ...baseOption().tooltip, formatter: tooltipTimeFormatter([{ valueFormatter: fmtW }, { valueFormatter: fmtW }, { valueFormatter: fmtW }]) },
    xAxis: timeAxis(span.value),
    yAxis: valueAxis('Watts', (v: number) => `${v}W`),
    series: [
      lineSeries('System', points.value.map((p) => [p.ts, p.system_power_w]), c.primary, true),
      lineSeries('CPU', points.value.map((p) => [p.ts, p.cpu_power_w]), c.accent),
      lineSeries('GPU', points.value.map((p) => [p.ts, p.gpu_power_w]), c.secondary),
    ],
  }
})

const usageOption = computed(() => {
  void theme.mode
  const c = getPalette()
  return {
    ...baseOption(),
    tooltip: { ...baseOption().tooltip, formatter: tooltipTimeFormatter([{ valueFormatter: fmtPct }, { valueFormatter: fmtPct }, { valueFormatter: fmtPct }]) },
    xAxis: timeAxis(span.value),
    yAxis: valueAxis('%', (v: number) => `${v}%`),
    series: [
      lineSeries('CPU', points.value.map((p) => [p.ts, p.cpu_pct]), c.primary, true),
      lineSeries('Memory', points.value.map((p) => [p.ts, p.mem_pct]), c.violet, true),
      lineSeries('GPU', points.value.map((p) => [p.ts, p.gpu_pct]), c.secondary),
    ],
  }
})

const thermalOption = computed(() => {
  void theme.mode
  const c = getPalette()
  return {
    ...baseOption(),
    grid: { left: 38, right: 16, top: 34, bottom: 26 },
    tooltip: { ...baseOption().tooltip, formatter: tooltipTimeFormatter([{ valueFormatter: fmtTemp }, { valueFormatter: fmtTemp }]) },
    xAxis: timeAxis(span.value),
    yAxis: valueAxis('°C', (v: number) => `${v}°`),
    series: [
      lineSeries('CPU', points.value.map((p) => [p.ts, p.cpu_temp_c]), c.warn, true),
      lineSeries('GPU', points.value.map((p) => [p.ts, p.gpu_temp_c]), c.crit, true),
    ],
  }
})

const networkOption = computed(() => {
  void theme.mode
  const c = getPalette()
  return {
    ...baseOption(),
    tooltip: { ...baseOption().tooltip, formatter: tooltipTimeFormatter([{ valueFormatter: fmtBps }, { valueFormatter: fmtBps }]) },
    xAxis: timeAxis(span.value),
    yAxis: valueAxis('Bytes/s', (v: number) => fmtBytes(v, 0)),
    series: [
      lineSeries('Download', points.value.map((p) => [p.ts, p.net_rx_bps]), c.info, true),
      lineSeries('Upload', points.value.map((p) => [p.ts, p.net_tx_bps]), c.good, true),
    ],
  }
})

const fpsOption = computed(() => {
  void theme.mode
  const c = getPalette()
  return {
    ...baseOption(),
    tooltip: { ...baseOption().tooltip, formatter: tooltipTimeFormatter([{ valueFormatter: (v: number) => `${v.toFixed(1)} fps` }]) },
    xAxis: timeAxis(span.value),
    yAxis: valueAxis('FPS', (v: number) => `${v}`),
    series: [
      lineSeries('FPS avg', points.value.map((p) => [p.ts, p.fps_avg]), c.good, true),
      lineSeries('1% low', points.value.map((p) => [p.ts, p.fps_low1]), c.warn, false),
    ],
  }
})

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
    toast('Endpoint updated')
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
    toast(agent.value.disabled ? 'Endpoint enabled' : 'Endpoint disabled')
    loadAgent()
  } catch (e: any) {
    toast(e?.message || 'Update failed', 'error')
  }
}

async function removeAgent() {
  if (!agent.value) return
  const ok = await confirmDialog({
    title: 'Move Device to Trash',
    message: `Move "${agent.value.name}" to the Trash Bin? You can restore it or trigger permanent agent self-destruct from Tool 3 → Trash.`,
    confirmText: 'Move to Trash',
    tone: 'danger',
  })
  if (!ok) return
  try {
    await api(`/agents/${id.value}/trash`, { method: 'POST', body: { reason: '' } })
    toast(`Moved "${agent.value.name}" to Trash Bin`)
    router.push('/endpoints')
  } catch (e: any) {
    toast(e?.message || 'Move to trash failed', 'error')
  }
}

watch(tab, (value) => {
  if (value === 'logs' && !logs.value.length) loadLogs()
  if (value === 'alerts' && !alerts.value.length) loadAlerts()
  if (value === 'history') loadHardwareHistory()
})

onMounted(() => {
  loadAll()
  offLive = onLive((event) => {
    if (event.type === 'hardware_history_updated' && event.agent_id === id.value) {
      loadHardwareHistory(true)
    } else if (event.type === 'agent_seen' && event.agent_id === id.value && agent.value) {
      agent.value.online = !agent.value.disabled
      agent.value.last_seen = Date.now()
    } else if (event.agent_id === id.value || event.type === 'alert_updated') {
      scheduleReload()
    }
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
          <RouterLink to="/endpoints" class="faint" style="font-size: 12px">← All endpoints</RouterLink>
        </div>
        <h1 class="page-title">{{ agent?.name || 'Endpoint' }}</h1>
        <p class="page-sub">
          {{ agent?.hostname }} · {{ agent?.os }} / {{ agent?.arch }} · v{{ agent?.version }}
          <span v-if="agent?.hardware_id" class="mono faint"> · ID {{ agent.hardware_id }}</span>
          <span v-if="agent?.serial_number" class="mono faint"> · S/N {{ agent.serial_number }}</span>
          <span v-if="agent" class="faint"> · enrolled {{ fmtDateTime(agent.enrolled_at) }}</span>
        </p>
      </div>
      <div class="page-actions">
        <div class="range-pills">
          <button v-for="r in [{ h: 1, l: '1H' }, { h: 6, l: '6H' }, { h: 24, l: '24H' }, { h: 168, l: '7D' }, { h: 720, l: '30D' }]" :key="r.h" class="range-pill" :class="{ active: hours === r.h }" @click="setHours(r.h)">{{ r.l }}</button>
        </div>
        <button v-if="operator" class="btn" @click="openEdit"><Icon name="edit" :size="15" /> Edit</button>
        <button v-if="admin" class="btn" @click="pushUpdate"><Icon name="upload" :size="15" /> Push update</button>
        <button v-if="admin" class="btn btn-icon btn-danger" title="Delete endpoint" @click="removeAgent"><Icon name="trash" :size="15" /></button>
      </div>
    </div>

    <div v-if="error" class="card" style="padding: 18px; border-color: var(--crit); margin-bottom: 16px">
      <div class="inline" style="color: var(--crit)"><Icon name="alert" :size="16" /> {{ error }}</div>
    </div>

    <div v-if="loading" class="loading-page"><span class="spinner" style="width: 26px; height: 26px"></span> Loading endpoint…</div>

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
        <div class="card" style="padding: 14px 16px"><div class="label">Frame telemetry</div><div class="mt-sm" style="font-size: 13px">{{ latest?.fps_avg ? `${latest.fps_avg.toFixed(0)} fps avg · ${latest.fps_low1?.toFixed(0) ?? '—'} 1% low` : 'Idle (auto-captured in games)' }}</div><div class="faint" style="font-size: 11px; margin-top: 3px">Zero-overlay ETW or JSON override</div></div>
        <div class="card" style="padding: 14px 16px"><div class="label">Tool 2 · Logs &amp; alerts</div><div class="mt-sm" style="font-size: 13px">{{ agent.stats?.open_alerts || 0 }} open alerts · {{ agent.stats?.logs?.toLocaleString() || 0 }} log events</div><div class="faint" style="font-size: 11px; margin-top: 3px">Recorded endpoint events</div></div>
      </div>

      <div class="tabs">
        <button class="tab" :class="{ active: tab === 'telemetry' }" @click="tab = 'telemetry'">Tool 1 · Hardware Telemetry</button>
        <button class="tab" :class="{ active: tab === 'history' }" @click="tab = 'history'">
          Hardware History
          <span class="faint">({{ hwHistory.length }}<template v-if="hwPending.length"> · {{ hwPending.length }} pending</template>)</span>
        </button>
        <button class="tab" :class="{ active: tab === 'logs' }" @click="tab = 'logs'">Tool 2 · Logs <span class="faint">({{ agent.stats?.logs || 0 }})</span></button>
        <button class="tab" :class="{ active: tab === 'alerts' }" @click="tab = 'alerts'">Tool 5 · Alerts <span class="faint">({{ agent.stats?.open_alerts || 0 }})</span></button>
      </div>

      <div v-if="tab === 'telemetry'">
        <div class="grid cols-3 mb">
          <div class="card span-2">
            <div class="card-head"><div><h3 class="card-title">Power draw</h3><p class="card-sub">Whole system, CPU and GPU wattage</p></div></div>
            <div class="card-body"><EndpointChart :option="powerOption" height="300px" /></div>
          </div>
          <div class="card">
            <div class="card-head"><div><h3 class="card-title">Thermals</h3><p class="card-sub">CPU and GPU temperatures</p></div></div>
            <div class="card-body"><EndpointChart :option="thermalOption" height="300px" /></div>
          </div>
        </div>
        <div class="grid cols-2 mb">
          <div class="card">
            <div class="card-head"><div><h3 class="card-title">Resource utilisation</h3><p class="card-sub">CPU, memory and GPU load</p></div></div>
            <div class="card-body"><EndpointChart :option="usageOption" height="264px" /></div>
          </div>
          <div class="card">
            <div class="card-head"><div><h3 class="card-title">Network throughput</h3><p class="card-sub">Receive and transmit rates</p></div></div>
            <div class="card-body"><EndpointChart :option="networkOption" height="264px" /></div>
          </div>
        </div>
        <div v-if="hasFps" class="card">
          <div class="card-head"><div><h3 class="card-title">Frame rate</h3><p class="card-sub">Average &amp; 1% low FPS (automatic zero-overlay gaming telemetry)</p></div></div>
          <div class="card-body">
            <EndpointChart :option="fpsOption" height="240px" />
          </div>
        </div>
      </div>

      <div v-else-if="tab === 'history'" class="form-grid" style="gap: 16px">
        <!-- Pending Changes (< 24h confirmation window) -->
        <div v-if="hwPending.length" class="card flush" style="border-color: var(--warn)">
          <div class="card-head" style="padding-bottom: 12px">
            <div>
              <h3 class="card-title">Pending Hardware Changes (24h confirmation window)</h3>
              <p class="card-sub">Parts disconnected or swapped less than 24 hours ago. If reconnected within 24h, they return to active automatically.</p>
            </div>
            <div class="card-actions">
              <span class="badge badge-warning">{{ hwPending.length }} pending</span>
            </div>
          </div>
          <div class="table-wrap">
            <table class="data">
              <thead>
                <tr>
                  <th>Part</th>
                  <th>Model / Name</th>
                  <th>Missing since</th>
                  <th>Auto-archives in</th>
                  <th v-if="operator"></th>
                </tr>
              </thead>
              <tbody>
                <tr v-for="p in hwPending" :key="p.id">
                  <td><span class="badge badge-warning">{{ partTypeLabel(p.part_type) }}</span></td>
                  <td class="cell-main">{{ p.part_label }}</td>
                  <td class="faint nowrap">{{ p.missing_since ? `${relative(p.missing_since)} (${fmtDateTime(p.missing_since)})` : '—' }}</td>
                  <td class="mono">{{ hoursRemaining(p.missing_since) }}</td>
                  <td v-if="operator" class="right">
                    <button class="btn btn-sm" @click="confirmPendingHw(p)">Archive Now</button>
                  </td>
                </tr>
              </tbody>
            </table>
          </div>
        </div>

        <!-- Confirmed Spare-Part / Replacement History -->
        <div class="card flush">
          <div class="card-head" style="padding-bottom: 12px">
            <div>
              <h3 class="card-title">Monitor &amp; Hardware Replacement History</h3>
              <p class="card-sub">Permanent record of monitors and hardware parts replaced, upgraded, or removed for 24+ hours.</p>
            </div>
            <div class="card-actions">
              <button class="btn btn-sm" @click="loadHardwareHistory(true)"><Icon name="refresh" :size="14" /> Refresh</button>
            </div>
          </div>
          <div v-if="loadingHw" class="empty"><span class="spinner"></span> Loading hardware history…</div>
          <div v-else-if="!hwHistory.length" class="empty" style="padding: 28px">
            <Icon name="box" />
            <div style="font-weight: 600; color: var(--text)">No hardware replacements recorded yet</div>
            <div class="faint" style="font-size: 12px; max-width: 480px; margin-top: 4px">
              Whenever a monitor, CPU, GPU, RAM, or storage drive is replaced or removed for 24 hours, the old part is archived here automatically.
            </div>
          </div>
          <div v-else class="table-wrap">
            <table class="data">
              <thead>
                <tr>
                  <th>Part</th>
                  <th>Change</th>
                  <th>Previous Part</th>
                  <th>New Part</th>
                  <th>Last Seen / Archived</th>
                  <th>IT Note</th>
                </tr>
              </thead>
              <tbody>
                <tr v-for="h in hwHistory" :key="h.id">
                  <td><span class="badge badge-info">{{ partTypeLabel(h.part_type) }}</span></td>
                  <td>
                    <span
                      class="badge"
                      :class="h.change_type === 'removed' ? 'badge-warning' : 'badge-good'"
                      style="text-transform: capitalize"
                    >
                      {{ h.change_type }}
                    </span>
                  </td>
                  <td class="cell-main">{{ h.old_label || '—' }}</td>
                  <td>{{ h.new_label || '—' }}</td>
                  <td class="faint nowrap" style="font-size: 11.5px">
                    <div>Gone: {{ h.last_seen_at ? fmtDateTime(h.last_seen_at) : '—' }}</div>
                    <div>Logged: {{ fmtDateTime(h.recorded_at) }}</div>
                  </td>
                  <td style="min-width: 190px">
                    <div v-if="editingNoteId === h.id" class="inline" style="gap: 4px">
                      <input
                        v-model="noteDraft"
                        class="input"
                        style="height: 28px; font-size: 12px"
                        placeholder="e.g. Broken screen, warranty swap"
                        @keydown.enter="saveHistoryNote(h)"
                        @keydown.esc="editingNoteId = null"
                      />
                      <button class="btn btn-sm btn-primary" @click="saveHistoryNote(h)">Save</button>
                    </div>
                    <div v-else class="between" style="gap: 6px">
                      <span :class="h.note ? '' : 'faint'" style="font-size: 12px">{{ h.note || '—' }}</span>
                      <button v-if="operator" class="btn btn-icon btn-sm" title="Edit note" @click="startNoteEdit(h)">
                        <Icon name="edit" :size="12" />
                      </button>
                    </div>
                  </td>
                </tr>
              </tbody>
            </table>
          </div>
        </div>

        <!-- Currently Tracked Active Hardware Baseline -->
        <div class="card flush">
          <div class="card-head" style="padding-bottom: 12px">
            <div>
              <h3 class="card-title">Currently Installed Hardware</h3>
              <p class="card-sub">Active monitors and internal components being tracked for changes.</p>
            </div>
            <div class="card-actions">
              <span class="badge badge-neutral">{{ hwActive.length }} tracked</span>
            </div>
          </div>
          <div v-if="!hwActive.length" class="empty" style="padding: 20px">Waiting for first inventory sync from agent.</div>
          <div v-else class="table-wrap">
            <table class="data">
              <thead>
                <tr>
                  <th>Part</th>
                  <th>Model / Name</th>
                  <th>First Seen</th>
                  <th>Last Seen</th>
                </tr>
              </thead>
              <tbody>
                <tr v-for="p in hwActive" :key="p.id">
                  <td><span class="badge badge-neutral">{{ partTypeLabel(p.part_type) }}</span></td>
                  <td class="cell-main">{{ p.part_label }}</td>
                  <td class="faint nowrap" style="font-size: 12px">{{ fmtDateTime(p.first_seen_at) }}</td>
                  <td class="faint nowrap" style="font-size: 12px">{{ relative(p.last_seen_at) }}</td>
                </tr>
              </tbody>
            </table>
          </div>
        </div>
      </div>

      <div v-else-if="tab === 'logs'" class="card flush">
        <div class="card-head" style="padding-bottom: 14px">
          <div><h3 class="card-title">Recent log events</h3><p class="card-sub">Security, error and warning entries from this endpoint</p></div>
          <div class="card-actions"><button class="btn btn-sm" @click="loadLogs"><Icon name="refresh" :size="14" /> Refresh</button><RouterLink :to="`/tools/logs?agent_id=${agent.id}`" class="btn btn-sm">Log explorer <Icon name="external" :size="13" /></RouterLink></div>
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
        <div class="card-head" style="padding-bottom: 14px"><div><h3 class="card-title">Endpoint alerts</h3><p class="card-sub">Open and historical alerts for this endpoint</p></div><div class="card-actions"><button class="btn btn-sm" @click="loadAlerts"><Icon name="refresh" :size="14" /> Refresh</button><RouterLink to="/tools/alerting" class="btn btn-sm">All alerts <Icon name="external" :size="13" /></RouterLink></div></div>
        <div v-if="!alerts.length" class="empty"><Icon name="shield" /> No alerts for this endpoint.</div>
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

    <Modal :open="showEdit" title="Edit endpoint" subtitle="Rename the endpoint, add tags or notes." @close="showEdit = false">
      <div class="form-grid">
        <div class="field"><label class="label">Display name</label><input v-model="editName" class="input" maxlength="100" /></div>
        <div class="field"><label class="label">Tags (comma separated)</label><input v-model="editTags" class="input" placeholder="office, workstation, lab" /></div>
        <div class="field"><label class="label">Notes</label><textarea v-model="editNotes" class="input" rows="4" placeholder="Asset owner, location, hardware details…"></textarea></div>
        <div class="inline between">
          <button class="btn" :class="agent?.disabled ? '' : 'btn-danger'" @click="toggleDisabled">{{ agent?.disabled ? 'Enable endpoint' : 'Disable endpoint' }}</button>
          <span class="faint" style="font-size: 11.5px">Disabled endpoints stop ingesting data.</span>
        </div>
      </div>
      <template #footer><button class="btn" @click="showEdit = false">Cancel</button><button class="btn btn-primary" @click="saveEdit">Save changes</button></template>
    </Modal>
  </div>
</template>
