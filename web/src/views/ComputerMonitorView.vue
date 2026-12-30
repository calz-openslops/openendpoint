<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, reactive, ref, watch } from 'vue'
import { RouterLink, useRoute, useRouter } from 'vue-router'
import EndpointChart from '../components/EndpointChart.vue'
import Icon from '../components/Icon.vue'
import { api, apiBlob, downloadBlob } from '../api'
import { onLive } from '../live'
import { toast } from '../toast'
import {
  baseOption,
  lineSeries,
  barSeries,
  stepSeries,
  gaugeOption,
  timeAxis,
  categoryAxis,
  valueAxis,
  tooltipTimeFormatter,
  getPalette,
} from '../charts'
import { theme } from '../theme'
import {
  fmtPct,
  fmtW,
  fmtEnergy,
  money,
  relative,
  fmtTemp,
  fmtBytes,
  fmtBps,
  fmtDuration,
  fmtDateTime,
} from '../utils'
import type { Agent, AgentMetricsStats, MetricPoint, MetricStat, PowerReport } from '../types'

type TimePreset = 'live' | '1h' | '3h' | '8h' | '24h' | '1w' | '1m' | 'custom'
type ChartKind = 'area' | 'line' | 'bar' | 'step' | 'gauge'
type MetricPanelKey = 'cpu' | 'ram' | 'gpu' | 'power' | 'thermal' | 'battery'

const TIME_PRESETS: Array<{ key: TimePreset; label: string; hours?: number }> = [
  { key: 'live', label: 'Live' },
  { key: '1h', label: '1H', hours: 1 },
  { key: '3h', label: '3H', hours: 3 },
  { key: '8h', label: '8H', hours: 8 },
  { key: '24h', label: '24H', hours: 24 },
  { key: '1w', label: '1W', hours: 168 },
  { key: '1m', label: '1M', hours: 720 },
  { key: 'custom', label: 'Custom' },
]

const CHART_TYPES: Array<{ key: ChartKind; label: string }> = [
  { key: 'area', label: 'Area' },
  { key: 'line', label: 'Line' },
  { key: 'bar', label: 'Bar' },
  { key: 'step', label: 'Step' },
  { key: 'gauge', label: 'Gauge' },
]

const CHART_PREF_KEY = 'openendpoint.tool1.chart_types.v1'

function loadChartPrefs(): Record<MetricPanelKey, ChartKind> {
  const defaults: Record<MetricPanelKey, ChartKind> = {
    cpu: 'area',
    ram: 'area',
    gpu: 'line',
    power: 'bar',
    thermal: 'line',
    battery: 'step',
  }
  try {
    const raw = localStorage.getItem(CHART_PREF_KEY)
    if (!raw) return defaults
    const parsed = JSON.parse(raw)
    return { ...defaults, ...parsed }
  } catch {
    return defaults
  }
}

function toLocalDateTimeInput(ms: number) {
  const d = new Date(ms)
  const pad = (n: number) => String(n).padStart(2, '0')
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}T${pad(d.getHours())}:${pad(d.getMinutes())}`
}

const route = useRoute()
const router = useRouter()
const id = computed(() => String(route.params.id || ''))

const allAgents = ref<Agent[]>([])
const agent = ref<Agent | null>(null)
const points = ref<MetricPoint[]>([])
const stats = ref<AgentMetricsStats | null>(null)
const powerReport = ref<PowerReport | null>(null)
const loading = ref(true)
const refreshing = ref(false)
const exporting = ref(false)
const error = ref('')
const updatedAt = ref(0)

const preset = ref<TimePreset>('live')
const customFrom = ref(toLocalDateTimeInput(Date.now() - 24 * 3_600_000))
const customTo = ref(toLocalDateTimeInput(Date.now()))
const chartTypes = reactive<Record<MetricPanelKey, ChartKind>>(loadChartPrefs())

let liveOff: (() => void) | undefined
let debounce: number | undefined

function setChartType(panel: MetricPanelKey, kind: ChartKind) {
  chartTypes[panel] = kind
  try {
    localStorage.setItem(CHART_PREF_KEY, JSON.stringify(chartTypes))
  } catch {
    /* ignore */
  }
}

function computeWindow(): { from: number; to: number; bucketMs: number } {
  const now = Date.now()
  if (preset.value === 'live') {
    // Rolling 15-minute live window with raw unbucketed samples
    return { from: now - 15 * 60_000, to: now, bucketMs: 0 }
  }
  if (preset.value === 'custom') {
    const f = new Date(customFrom.value).getTime()
    const t = new Date(customTo.value).getTime()
    const from = Number.isFinite(f) ? f : now - 24 * 3_600_000
    const to = Number.isFinite(t) && t > from ? t : now
    const span = to - from
    const bucketMs = span <= 3_600_000 ? 0 : Math.max(60_000, Math.round(span / 180))
    return { from, to, bucketMs }
  }
  const def = TIME_PRESETS.find((p) => p.key === preset.value)
  const hours = def?.hours || 24
  const span = hours * 3_600_000
  const bucketMs = hours <= 1 ? 0 : Math.max(60_000, Math.round(span / 180))
  return { from: now - span, to: now, bucketMs }
}

const activeWindow = ref(computeWindow())

async function loadAllAgents() {
  try {
    const res = await api<{ agents: Agent[] }>('/agents')
    allAgents.value = res.agents
  } catch {
    /* ignore */
  }
}

async function loadData(quiet = false) {
  if (!id.value) return
  if (!quiet) loading.value = true
  else refreshing.value = true
  error.value = ''

  const win = computeWindow()
  activeWindow.value = win

  try {
    const [agentRes, metricsRes, reportRes] = await Promise.all([
      api<Agent>(`/agents/${id.value}`),
      api<{ points: MetricPoint[]; stats: AgentMetricsStats }>(
        `/agents/${id.value}/metrics?from=${win.from}&to=${win.to}&bucket_ms=${win.bucketMs}&limit=1500`,
      ),
      api<PowerReport>(
        `/reports/power?agent_id=${encodeURIComponent(id.value)}&from=${win.from}&to=${win.to}`,
      ),
    ])
    agent.value = agentRes
    points.value = metricsRes.points || []
    stats.value = metricsRes.stats || null
    powerReport.value = reportRes
    updatedAt.value = Date.now()
  } catch (e: any) {
    error.value = e?.message || 'Failed to load computer telemetry'
  } finally {
    loading.value = false
    refreshing.value = false
  }
}

function selectPreset(next: TimePreset) {
  preset.value = next
  if (next === 'custom') {
    const w = activeWindow.value
    customFrom.value = toLocalDateTimeInput(w.from)
    customTo.value = toLocalDateTimeInput(w.to)
    return
  }
  loadData(true)
}

function applyCustomRange() {
  const f = new Date(customFrom.value).getTime()
  const t = new Date(customTo.value).getTime()
  if (!Number.isFinite(f) || !Number.isFinite(t) || t <= f) {
    toast('End time must be after start time', 'error')
    return
  }
  loadData(true)
}

function switchComputer(nextId: string) {
  if (nextId && nextId !== id.value) {
    router.push(`/tools/hardware/${nextId}`)
  }
}

async function exportCsv() {
  if (!agent.value) return
  exporting.value = true
  try {
    const { from, to } = activeWindow.value
    const blob = await apiBlob(
      `/reports/export?agent_id=${encodeURIComponent(agent.value.id)}&from=${from}&to=${to}`,
    )
    const slug = agent.value.name.toLowerCase().replace(/[^a-z0-9]+/g, '-')
    downloadBlob(blob, `openendpoint-${slug}-${preset.value}.csv`)
    toast('Exported CSV')
  } catch (e: any) {
    toast(e?.message || 'Export failed', 'error')
  } finally {
    exporting.value = false
  }
}

// Live streaming append when preset === 'live'
function handleLiveMetric(event: any) {
  if (event.agent_id !== id.value) return
  if (preset.value === 'live') {
    const memUsed = typeof event.mem_used === 'number' ? event.mem_used : agent.value?.mem_used ?? 0
    const memTotal = typeof event.mem_total === 'number' ? event.mem_total : agent.value?.mem_total ?? 0
    const memPct = memTotal > 0 ? (memUsed / memTotal) * 100 : null
    const pt: MetricPoint = {
      ts: typeof event.ts === 'number' && event.ts > 0 ? event.ts : Date.now(),
      cpu_pct: typeof event.cpu_pct === 'number' ? event.cpu_pct : null,
      mem_pct: memPct,
      cpu_temp_c: typeof event.cpu_temp_c === 'number' ? event.cpu_temp_c : null,
      gpu_temp_c: typeof event.gpu_temp_c === 'number' ? event.gpu_temp_c : null,
      gpu_pct: typeof event.gpu_pct === 'number' ? event.gpu_pct : null,
      cpu_power_w: typeof event.cpu_power_w === 'number' ? event.cpu_power_w : null,
      gpu_power_w: typeof event.gpu_power_w === 'number' ? event.gpu_power_w : null,
      system_power_w: typeof event.system_power_w === 'number' ? event.system_power_w : null,
      net_rx_bps: typeof event.net_rx_bps === 'number' ? event.net_rx_bps : null,
      net_tx_bps: typeof event.net_tx_bps === 'number' ? event.net_tx_bps : null,
      disk_read_bps: typeof event.disk_read_bps === 'number' ? event.disk_read_bps : null,
      disk_write_bps: typeof event.disk_write_bps === 'number' ? event.disk_write_bps : null,
      disk_pct: null,
      fps_avg: null,
      fps_max: null,
      fps_low1: null,
      battery_pct: typeof event.battery_pct === 'number' ? event.battery_pct : null,
      battery_health_pct: typeof event.battery_health_pct === 'number' ? event.battery_health_pct : null,
    }
    const cutoff = Date.now() - 15 * 60_000
    points.value = [...points.value.filter((p) => p.ts >= cutoff), pt]
    if (agent.value) {
      agent.value = {
        ...agent.value,
        online: !agent.value.disabled,
        last_seen: Date.now(),
        cpu_pct: pt.cpu_pct ?? agent.value.cpu_pct,
        mem_pct: pt.mem_pct ?? agent.value.mem_pct,
        gpu_pct: pt.gpu_pct ?? agent.value.gpu_pct,
        cpu_temp_c: pt.cpu_temp_c ?? agent.value.cpu_temp_c,
        gpu_temp_c: pt.gpu_temp_c ?? agent.value.gpu_temp_c,
        system_power_w: pt.system_power_w ?? agent.value.system_power_w,
        battery_pct: pt.battery_pct ?? agent.value.battery_pct,
        battery_health_pct: pt.battery_health_pct ?? agent.value.battery_health_pct,
      }
    }
    updatedAt.value = Date.now()
  }
  clearTimeout(debounce)
  debounce = window.setTimeout(() => loadData(true), 4000)
}

const latest = computed(() => (points.value.length ? points.value[points.value.length - 1] : null))
const energyRow = computed(() => powerReport.value?.agents?.[0] || null)
const spanMs = computed(() => Math.max(60_000, activeWindow.value.to - activeWindow.value.from))

function fallbackStat(values: Array<number | null | undefined>, backend?: MetricStat): MetricStat {
  if (backend && (backend.min != null || backend.avg != null || backend.peak != null)) return backend
  const nums = values.filter((v): v is number => typeof v === 'number' && Number.isFinite(v))
  if (!nums.length) return { min: null, avg: null, peak: null }
  return {
    min: Math.min(...nums),
    avg: nums.reduce((a, b) => a + b, 0) / nums.length,
    peak: Math.max(...nums),
  }
}

const cpuStat = computed(() => fallbackStat(points.value.map((p) => p.cpu_pct), stats.value?.cpu_pct))
const ramStat = computed(() => fallbackStat(points.value.map((p) => p.mem_pct), stats.value?.mem_pct))
const gpuStat = computed(() => fallbackStat(points.value.map((p) => p.gpu_pct), stats.value?.gpu_pct))
const powerStat = computed(() => fallbackStat(points.value.map((p) => p.system_power_w), stats.value?.system_power_w))
const cpuTempStat = computed(() => fallbackStat(points.value.map((p) => p.cpu_temp_c), stats.value?.cpu_temp_c))
const gpuTempStat = computed(() => fallbackStat(points.value.map((p) => p.gpu_temp_c), stats.value?.gpu_temp_c))
const batteryStat = computed(() => fallbackStat(points.value.map((p) => p.battery_pct), stats.value?.battery_pct))

const hasBattery = computed(() =>
  agent.value?.battery_pct != null ||
  agent.value?.battery_health_pct != null ||
  points.value.some((p) => p.battery_pct != null || p.battery_health_pct != null),
)

// Helper to build any of the 5 chart types for a given series list
function buildChartOption(
  kind: ChartKind,
  opts: {
    unit: string
    yFormat: (v: number) => string
    tooltipFormat: (v: number) => string
    gaugeLabel: string
    gaugeValue: number | null | undefined
    gaugeMax: number
    gaugeColor: string
    series: Array<{ name: string; color: string; values: Array<[number, number | null | undefined]> }>
  },
) {
  void theme.mode
  const c = getPalette()
  if (kind === 'gauge') {
    return gaugeOption(
      opts.gaugeLabel,
      opts.gaugeValue,
      opts.gaugeMax,
      opts.unit,
      opts.gaugeColor,
      opts.tooltipFormat,
    )
  }

  const base = baseOption()
  if (kind === 'bar') {
    const labels = points.value.map((p) => {
      const d = new Date(p.ts)
      return spanMs.value > 3 * 86_400_000
        ? d.toLocaleDateString([], { month: 'short', day: '2-digit' })
        : d.toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' })
    })
    return {
      ...base,
      tooltip: {
        ...base.tooltip,
        formatter: (params: any) => {
          const list = Array.isArray(params) ? params : [params]
          if (!list.length) return ''
          const time = list[0]?.axisValueLabel || ''
          const rows = list
            .map((p: any) => {
              const v = Number(p.value)
              return `<div style="display:flex;justify-content:space-between;gap:20px;margin-top:4px"><span>${p.marker} ${p.seriesName}</span><b style="font-family:monospace">${Number.isFinite(v) ? opts.tooltipFormat(v) : '—'}</b></div>`
            })
            .join('')
          return `<div style="font-size:11px;color:${c.muted}">${time}</div>${rows}`
        },
      },
      xAxis: categoryAxis(labels),
      yAxis: valueAxis(opts.unit, opts.yFormat),
      series: opts.series.map((s) =>
        barSeries(s.name, s.values.map((v) => v[1] ?? null), s.color),
      ),
    }
  }

  const makeSeries = (s: { name: string; color: string; values: Array<[number, number | null | undefined]> }) => {
    if (kind === 'step') return stepSeries(s.name, s.values, s.color)
    return lineSeries(s.name, s.values, s.color, kind === 'area')
  }

  return {
    ...base,
    tooltip: {
      ...base.tooltip,
      formatter: tooltipTimeFormatter(opts.series.map(() => ({ valueFormatter: opts.tooltipFormat }))),
    },
    xAxis: timeAxis(spanMs.value),
    yAxis: valueAxis(opts.unit, opts.yFormat),
    series: opts.series.map(makeSeries),
  }
}

const cpuOption = computed(() => {
  const c = getPalette()
  return buildChartOption(chartTypes.cpu, {
    unit: '%',
    yFormat: (v) => `${v}%`,
    tooltipFormat: (v) => fmtPct(v, 1),
    gaugeLabel: 'Current CPU',
    gaugeValue: latest.value?.cpu_pct ?? agent.value?.cpu_pct,
    gaugeMax: 100,
    gaugeColor: c.primary,
    series: [{ name: 'CPU %', color: c.primary, values: points.value.map((p) => [p.ts, p.cpu_pct]) }],
  })
})

const ramOption = computed(() => {
  const c = getPalette()
  return buildChartOption(chartTypes.ram, {
    unit: '%',
    yFormat: (v) => `${v}%`,
    tooltipFormat: (v) => fmtPct(v, 1),
    gaugeLabel: 'Current RAM',
    gaugeValue: latest.value?.mem_pct ?? agent.value?.mem_pct,
    gaugeMax: 100,
    gaugeColor: c.violet,
    series: [{ name: 'RAM %', color: c.violet, values: points.value.map((p) => [p.ts, p.mem_pct]) }],
  })
})

const gpuOption = computed(() => {
  const c = getPalette()
  return buildChartOption(chartTypes.gpu, {
    unit: '%',
    yFormat: (v) => `${v}%`,
    tooltipFormat: (v) => fmtPct(v, 1),
    gaugeLabel: 'Current GPU',
    gaugeValue: latest.value?.gpu_pct ?? agent.value?.gpu_pct,
    gaugeMax: 100,
    gaugeColor: c.secondary,
    series: [{ name: 'GPU %', color: c.secondary, values: points.value.map((p) => [p.ts, p.gpu_pct]) }],
  })
})

const powerOption = computed(() => {
  const c = getPalette()
  const peakW = Math.max(100, Math.ceil(((powerStat.value.peak || 150) * 1.2) / 50) * 50)
  return buildChartOption(chartTypes.power, {
    unit: 'W',
    yFormat: (v) => `${v}W`,
    tooltipFormat: fmtW,
    gaugeLabel: 'System Watts',
    gaugeValue: latest.value?.system_power_w ?? agent.value?.system_power_w,
    gaugeMax: peakW,
    gaugeColor: c.warn,
    series: [
      { name: 'System', color: c.primary, values: points.value.map((p) => [p.ts, p.system_power_w]) },
      { name: 'CPU', color: c.accent, values: points.value.map((p) => [p.ts, p.cpu_power_w]) },
      { name: 'GPU', color: c.secondary, values: points.value.map((p) => [p.ts, p.gpu_power_w]) },
    ],
  })
})

const thermalOption = computed(() => {
  const c = getPalette()
  return buildChartOption(chartTypes.thermal, {
    unit: '°C',
    yFormat: (v) => `${v}°`,
    tooltipFormat: fmtTemp,
    gaugeLabel: 'CPU Temp',
    gaugeValue: latest.value?.cpu_temp_c ?? agent.value?.cpu_temp_c,
    gaugeMax: 105,
    gaugeColor: c.crit,
    series: [
      { name: 'CPU °C', color: c.warn, values: points.value.map((p) => [p.ts, p.cpu_temp_c]) },
      { name: 'GPU °C', color: c.crit, values: points.value.map((p) => [p.ts, p.gpu_temp_c]) },
    ],
  })
})

const batteryOption = computed(() => {
  const c = getPalette()
  return buildChartOption(chartTypes.battery, {
    unit: '%',
    yFormat: (v) => `${v}%`,
    tooltipFormat: (v) => fmtPct(v, 0),
    gaugeLabel: 'Battery Health',
    gaugeValue: agent.value?.battery_health_pct ?? agent.value?.battery_pct,
    gaugeMax: 100,
    gaugeColor: c.good,
    series: [
      { name: 'Charge %', color: c.good, values: points.value.map((p) => [p.ts, p.battery_pct]) },
      { name: 'Lifespan %', color: c.primary, values: points.value.map((p) => [p.ts, p.battery_health_pct]) },
    ],
  })
})

watch(id, () => {
  loadData(false)
})

onMounted(() => {
  loadAllAgents()
  loadData(false)
  liveOff = onLive((event) => {
    if (event.type === 'metrics' && event.agent_id === id.value) {
      handleLiveMetric(event)
    } else if (event.type === 'agent_seen' && event.agent_id === id.value) {
      clearTimeout(debounce)
      debounce = window.setTimeout(() => loadData(true), 2000)
    }
  })
})

onBeforeUnmount(() => {
  liveOff?.()
  clearTimeout(debounce)
})
</script>

<template>
  <div>
    <!-- Header -->
    <div class="page-head">
      <div>
        <div class="inline" style="gap: 10px; margin-bottom: 6px">
          <RouterLink to="/tools/hardware" class="faint" style="font-size: 12.5px">← All computers</RouterLink>
          <span v-if="agent" class="badge" :class="agent.disabled ? 'badge-neutral' : agent.online ? 'badge-good' : 'badge-warning'">
            <span class="status-dot" :class="{ online: agent.online && !agent.disabled }"></span>
            {{ agent.disabled ? 'disabled' : agent.online ? 'online' : 'offline' }}
          </span>
        </div>
        <h1 class="page-title">{{ agent?.name || 'Computer Performance' }}</h1>
        <p class="page-sub">
          <template v-if="agent">
            {{ agent.hostname }} · <span style="text-transform: capitalize">{{ agent.os }}</span> / {{ agent.arch }} · Uptime {{ fmtDuration(agent.uptime_s) }}
          </template>
          <span v-if="updatedAt" class="faint"> · updated {{ relative(updatedAt) }}</span>
        </p>
      </div>

      <div class="page-actions">
        <select
          v-if="allAgents.length > 1"
          :value="id"
          class="select"
          style="min-width: 190px"
          @change="switchComputer(($event.target as HTMLSelectElement).value)"
        >
          <option v-for="a in allAgents" :key="a.id" :value="a.id">
            {{ a.name }}{{ a.online ? '' : ' · offline' }}
          </option>
        </select>
        <RouterLink v-if="agent" :to="`/endpoints/${id}?tab=history`" class="btn">
          <Icon name="clock" :size="15" /> Hardware History
        </RouterLink>
        <button class="btn" :disabled="exporting || !agent" @click="exportCsv">
          <span v-if="exporting" class="spinner"></span>
          <Icon v-else name="download" :size="15" /> Export CSV
        </button>
        <button class="btn btn-icon" :disabled="refreshing" title="Refresh" @click="loadData(true)">
          <Icon name="refresh" :size="16" :class="refreshing ? 'spinner' : ''" />
        </button>
      </div>
    </div>

    <!-- Time Range Selector Bar -->
    <div class="card mb">
      <div class="card-body between wrap" style="gap: 12px">
        <div class="inline wrap" style="gap: 10px">
          <div class="range-pills">
            <button
              v-for="p in TIME_PRESETS"
              :key="p.key"
              class="range-pill"
              :class="{ active: preset === p.key }"
              @click="selectPreset(p.key)"
            >
              <span v-if="p.key === 'live'" class="status-dot online" style="margin-right: 4px"></span>{{ p.label }}
            </button>
          </div>

          <div v-if="preset === 'custom'" class="inline wrap" style="gap: 8px">
            <input v-model="customFrom" type="datetime-local" class="input" style="width: 195px" />
            <span class="faint">to</span>
            <input v-model="customTo" type="datetime-local" class="input" style="width: 195px" />
            <button class="btn btn-sm btn-primary" @click="applyCustomRange">Apply</button>
          </div>
        </div>

        <div class="faint mono" style="font-size: 11.5px">
          {{ fmtDateTime(activeWindow.from) }} → {{ fmtDateTime(activeWindow.to) }}
          <span v-if="stats"> · {{ stats.samples.toLocaleString() }} samples</span>
        </div>
      </div>
    </div>

    <div v-if="error" class="card mb" style="padding: 16px; border-color: var(--crit)">
      <div class="inline" style="color: var(--crit)"><Icon name="alert" :size="16" /> {{ error }}</div>
    </div>

    <div v-if="loading" class="loading-page">
      <span class="spinner" style="width: 24px; height: 24px"></span> Loading computer performance…
    </div>

    <template v-else-if="agent">
      <!-- Row 1: CPU & RAM -->
      <div class="grid cols-2 mb">
        <!-- CPU Performance -->
        <div class="card">
          <div class="card-head">
            <div>
              <h3 class="card-title">CPU Usage</h3>
              <p class="card-sub">Processor load · Temp {{ fmtTemp(latest?.cpu_temp_c ?? agent.cpu_temp_c) }}</p>
            </div>
            <div class="chart-type-pills">
              <button
                v-for="ct in CHART_TYPES"
                :key="ct.key"
                class="chart-type-pill"
                :class="{ active: chartTypes.cpu === ct.key }"
                @click="setChartType('cpu', ct.key)"
              >{{ ct.label }}</button>
            </div>
          </div>
          <div class="card-body">
            <div class="stat-trio">
              <div class="stat-trio-item"><div class="k">Current</div><div class="v">{{ fmtPct(latest?.cpu_pct ?? agent.cpu_pct, 1) }}</div></div>
              <div class="stat-trio-item"><div class="k">Min</div><div class="v">{{ fmtPct(cpuStat.min, 1) }}</div></div>
              <div class="stat-trio-item"><div class="k">Avg</div><div class="v">{{ fmtPct(cpuStat.avg, 1) }}</div></div>
              <div class="stat-trio-item"><div class="k">Peak</div><div class="v">{{ fmtPct(cpuStat.peak, 1) }}</div></div>
            </div>
            <EndpointChart :option="cpuOption" height="240px" />
          </div>
        </div>

        <!-- RAM Performance -->
        <div class="card">
          <div class="card-head">
            <div>
              <h3 class="card-title">RAM Usage</h3>
              <p class="card-sub">
                {{ agent.mem_total ? `${fmtBytes(agent.mem_used, 1)} of ${fmtBytes(agent.mem_total, 0)}` : 'Memory utilisation' }}
              </p>
            </div>
            <div class="chart-type-pills">
              <button
                v-for="ct in CHART_TYPES"
                :key="ct.key"
                class="chart-type-pill"
                :class="{ active: chartTypes.ram === ct.key }"
                @click="setChartType('ram', ct.key)"
              >{{ ct.label }}</button>
            </div>
          </div>
          <div class="card-body">
            <div class="stat-trio">
              <div class="stat-trio-item"><div class="k">Current</div><div class="v">{{ fmtPct(latest?.mem_pct ?? agent.mem_pct, 1) }}</div></div>
              <div class="stat-trio-item"><div class="k">Min</div><div class="v">{{ fmtPct(ramStat.min, 1) }}</div></div>
              <div class="stat-trio-item"><div class="k">Avg</div><div class="v">{{ fmtPct(ramStat.avg, 1) }}</div></div>
              <div class="stat-trio-item"><div class="k">Peak</div><div class="v">{{ fmtPct(ramStat.peak, 1) }}</div></div>
            </div>
            <EndpointChart :option="ramOption" height="240px" />
          </div>
        </div>
      </div>

      <!-- Row 2: GPU & Power Consumption -->
      <div class="grid cols-2 mb">
        <!-- GPU Performance -->
        <div class="card">
          <div class="card-head">
            <div>
              <h3 class="card-title">GPU Usage</h3>
              <p class="card-sub">Graphics load · Temp {{ fmtTemp(latest?.gpu_temp_c ?? agent.gpu_temp_c) }}</p>
            </div>
            <div class="chart-type-pills">
              <button
                v-for="ct in CHART_TYPES"
                :key="ct.key"
                class="chart-type-pill"
                :class="{ active: chartTypes.gpu === ct.key }"
                @click="setChartType('gpu', ct.key)"
              >{{ ct.label }}</button>
            </div>
          </div>
          <div class="card-body">
            <div class="stat-trio">
              <div class="stat-trio-item"><div class="k">Current</div><div class="v">{{ fmtPct(latest?.gpu_pct ?? agent.gpu_pct, 1) }}</div></div>
              <div class="stat-trio-item"><div class="k">Min</div><div class="v">{{ fmtPct(gpuStat.min, 1) }}</div></div>
              <div class="stat-trio-item"><div class="k">Avg</div><div class="v">{{ fmtPct(gpuStat.avg, 1) }}</div></div>
              <div class="stat-trio-item"><div class="k">Peak</div><div class="v">{{ fmtPct(gpuStat.peak, 1) }}</div></div>
            </div>
            <EndpointChart :option="gpuOption" height="240px" />
          </div>
        </div>

        <!-- Power & Energy -->
        <div class="card">
          <div class="card-head">
            <div>
              <h3 class="card-title">Power &amp; Energy</h3>
              <p class="card-sub">
                {{ fmtEnergy(energyRow?.total_kwh ?? powerReport?.totals.kwh ?? 0) }}
                ({{ money(energyRow?.cost ?? powerReport?.totals.cost ?? 0, powerReport?.currency || 'USD') }}) in window
              </p>
            </div>
            <div class="chart-type-pills">
              <button
                v-for="ct in CHART_TYPES"
                :key="ct.key"
                class="chart-type-pill"
                :class="{ active: chartTypes.power === ct.key }"
                @click="setChartType('power', ct.key)"
              >{{ ct.label }}</button>
            </div>
          </div>
          <div class="card-body">
            <div class="stat-trio">
              <div class="stat-trio-item"><div class="k">Current</div><div class="v">{{ fmtW(latest?.system_power_w ?? agent.system_power_w) }}</div></div>
              <div class="stat-trio-item"><div class="k">Min</div><div class="v">{{ fmtW(powerStat.min) }}</div></div>
              <div class="stat-trio-item"><div class="k">Avg</div><div class="v">{{ fmtW(powerStat.avg) }}</div></div>
              <div class="stat-trio-item"><div class="k">Peak</div><div class="v">{{ fmtW(powerStat.peak) }}</div></div>
            </div>
            <EndpointChart :option="powerOption" height="240px" />
          </div>
        </div>
      </div>

      <!-- Row 3: Thermals & Laptop Battery Lifespan -->
      <div class="grid cols-2 mb">
        <!-- Thermals -->
        <div class="card">
          <div class="card-head">
            <div>
              <h3 class="card-title">Thermals</h3>
              <p class="card-sub">CPU &amp; GPU package temperatures</p>
            </div>
            <div class="chart-type-pills">
              <button
                v-for="ct in CHART_TYPES"
                :key="ct.key"
                class="chart-type-pill"
                :class="{ active: chartTypes.thermal === ct.key }"
                @click="setChartType('thermal', ct.key)"
              >{{ ct.label }}</button>
            </div>
          </div>
          <div class="card-body">
            <div class="stat-trio">
              <div class="stat-trio-item"><div class="k">CPU Now</div><div class="v">{{ fmtTemp(latest?.cpu_temp_c ?? agent.cpu_temp_c) }}</div></div>
              <div class="stat-trio-item"><div class="k">CPU Min</div><div class="v">{{ fmtTemp(cpuTempStat.min) }}</div></div>
              <div class="stat-trio-item"><div class="k">CPU Avg</div><div class="v">{{ fmtTemp(cpuTempStat.avg) }}</div></div>
              <div class="stat-trio-item"><div class="k">CPU / GPU Peak</div><div class="v">{{ fmtTemp(cpuTempStat.peak) }} / {{ fmtTemp(gpuTempStat.peak) }}</div></div>
            </div>
            <EndpointChart :option="thermalOption" height="220px" />
            <div
              v-if="agent.os === 'windows' && (latest?.cpu_temp_c ?? agent.cpu_temp_c) === null"
              class="faint"
              style="font-size: 11.5px; margin-top: 8px"
            >
              Windows desktop boards that don't expose ACPI thermal zones require <strong>LibreHardwareMonitor</strong> (or OpenHardwareMonitor) WMI running to read CPU die temperature without installing unsigned kernel drivers.
            </div>
          </div>
        </div>

        <!-- Laptop Battery & Lifespan -->
        <div class="card">
          <div class="card-head">
            <div>
              <h3 class="card-title">Battery &amp; Lifespan</h3>
              <p class="card-sub">
                {{ hasBattery ? (agent.battery_state ? `State: ${agent.battery_state}` : 'Laptop battery health & charge') : 'Desktop or AC-powered computer' }}
              </p>
            </div>
            <div v-if="hasBattery" class="chart-type-pills">
              <button
                v-for="ct in CHART_TYPES"
                :key="ct.key"
                class="chart-type-pill"
                :class="{ active: chartTypes.battery === ct.key }"
                @click="setChartType('battery', ct.key)"
              >{{ ct.label }}</button>
            </div>
          </div>
          <div class="card-body">
            <template v-if="hasBattery">
              <div class="stat-trio">
                <div class="stat-trio-item"><div class="k">Lifespan</div><div class="v">{{ fmtPct(agent.battery_health_pct, 0) }}</div></div>
                <div class="stat-trio-item"><div class="k">Charge</div><div class="v">{{ fmtPct(latest?.battery_pct ?? agent.battery_pct, 0) }}</div></div>
                <div class="stat-trio-item"><div class="k">Min / Peak</div><div class="v">{{ fmtPct(batteryStat.min, 0) }} / {{ fmtPct(batteryStat.peak, 0) }}</div></div>
                <div class="stat-trio-item"><div class="k">Cycles</div><div class="v">{{ agent.battery_cycles ?? '—' }}</div></div>
              </div>
              <EndpointChart :option="batteryOption" height="220px" />
            </template>
            <div v-else class="empty" style="padding: 58px 20px">
              <Icon name="power" />
              <div style="font-weight: 600; color: var(--text)">No battery sensor reported</div>
              <p style="max-width: 340px; margin: 6px auto 0">
                Desktops and servers run on AC power. Laptop battery lifespan, charge level, and cycle count will appear here automatically once reported by the agent.
              </p>
            </div>
          </div>
        </div>
      </div>

      <!-- Compact Storage & Network Strip -->
      <div class="grid cols-2">
        <div class="card" style="padding: 14px 18px">
          <div class="between">
            <div class="label" style="margin: 0">Storage</div>
            <div class="mono" style="font-size: 12.5px">
              {{ agent.disk_total ? `${fmtBytes(agent.disk_used)} / ${fmtBytes(agent.disk_total)} (${fmtPct(agent.disk_pct)})` : '—' }}
            </div>
          </div>
          <div class="progress mt-sm">
            <div :style="{ width: Math.min(100, agent.disk_pct || 0) + '%' }"></div>
          </div>
        </div>

        <div class="card" style="padding: 14px 18px">
          <div class="between">
            <div class="label" style="margin: 0">Network &amp; Energy Record</div>
            <div class="mono" style="font-size: 12.5px">
              ↓ {{ fmtBps(latest?.net_rx_bps ?? agent.net_rx_bps) }} · ↑ {{ fmtBps(latest?.net_tx_bps ?? agent.net_tx_bps) }}
            </div>
          </div>
          <div class="between mt-sm faint" style="font-size: 11.5px">
            <span>Runtime: {{ fmtDuration(energyRow?.runtime_seconds) }} · Rate: {{ powerReport?.electricity_rate ?? 0 }} {{ powerReport?.currency || 'USD' }}/kWh</span>
            <RouterLink :to="`/endpoints/${agent.id}`" style="color: var(--primary-ink); font-weight: 600">
              Full endpoint profile →
            </RouterLink>
          </div>
        </div>
      </div>
    </template>
  </div>
</template>
