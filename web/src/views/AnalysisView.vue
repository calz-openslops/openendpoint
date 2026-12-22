<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import Icon from '../components/Icon.vue'
import PhoenixChart from '../components/PhoenixChart.vue'
import { api } from '../api'
import { toast } from '../toast'
import { onLive } from '../live'
import {
  baseOption, lineSeries, barSeries, timeAxis, valueAxis, categoryAxis, tooltipTimeFormatter, COLORS, SERIES_COLORS,
} from '../charts'
import { fmtBytes, fmtNumber, fmtTime } from '../utils'
import type { Agent } from '../types'

interface MetricDef {
  key: string
  label: string
  short: string
  unit: string
  color: string
  format: (v: number) => string
  axis: 'left' | 'right'
}

const metrics: MetricDef[] = [
  { key: 'cpu_pct', label: 'CPU usage', short: 'CPU', unit: '%', color: COLORS.teal, format: (v) => `${v.toFixed(1)}%`, axis: 'left' },
  { key: 'mem_pct', label: 'Memory usage', short: 'Memory', unit: '%', color: COLORS.violet, format: (v) => `${v.toFixed(1)}%`, axis: 'left' },
  { key: 'gpu_pct', label: 'GPU usage', short: 'GPU', unit: '%', color: COLORS.security, format: (v) => `${v.toFixed(1)}%`, axis: 'left' },
  { key: 'cpu_temp_c', label: 'CPU temperature', short: 'CPU temp', unit: '°C', color: COLORS.warn, format: (v) => `${v.toFixed(0)}°C`, axis: 'right' },
  { key: 'gpu_temp_c', label: 'GPU temperature', short: 'GPU temp', unit: '°C', color: COLORS.crit, format: (v) => `${v.toFixed(0)}°C`, axis: 'right' },
  { key: 'cpu_power_w', label: 'CPU power', short: 'CPU W', unit: 'W', color: COLORS.ice, format: (v) => `${v.toFixed(0)} W`, axis: 'right' },
  { key: 'gpu_power_w', label: 'GPU power', short: 'GPU W', unit: 'W', color: COLORS.orange, format: (v) => `${v.toFixed(0)} W`, axis: 'right' },
  { key: 'system_power_w', label: 'System power', short: 'System W', unit: 'W', color: COLORS.teal, format: (v) => `${v.toFixed(0)} W`, axis: 'right' },
  { key: 'net_rx_bps', label: 'Network download', short: 'Download', unit: 'B/s', color: COLORS.info, format: (v) => fmtBytes(v, 1) + '/s', axis: 'right' },
  { key: 'net_tx_bps', label: 'Network upload', short: 'Upload', unit: 'B/s', color: COLORS.good, format: (v) => fmtBytes(v, 1) + '/s', axis: 'right' },
  { key: 'fps_avg', label: 'Frame rate', short: 'FPS', unit: 'fps', color: COLORS.good, format: (v) => `${v.toFixed(0)} fps`, axis: 'right' },
]

const chartTypes = [
  { key: 'line', label: 'Line', icon: 'activity' },
  { key: 'area', label: 'Area', icon: 'chart' },
  { key: 'column', label: 'Column', icon: 'chart' },
  { key: 'bar', label: 'Bar', icon: 'chart' },
  { key: 'pie', label: 'Pie', icon: 'chart' },
  { key: 'column-line', label: 'Column + line', icon: 'chart' },
]

// The studio remembers the selected computer, range, chart type and metrics
// so switching tabs or reloading the page restores the same view.
const STORAGE_KEY = 'phoenix.analysis.view.v1'
const RANGES = [1, 6, 24, 168, 720]
const METRIC_KEYS = metrics.map((m) => m.key)
const CHART_KEYS = chartTypes.map((c) => c.key)

interface SavedView {
  agentId?: string
  hours?: number
  chartType?: string
  selected?: string[]
}

function readSavedView(): SavedView {
  try {
    const raw = localStorage.getItem(STORAGE_KEY)
    return raw ? (JSON.parse(raw) as SavedView) : {}
  } catch {
    return {}
  }
}

const saved = readSavedView()
const agents = ref<Agent[]>([])
const agentId = ref(typeof saved.agentId === 'string' ? saved.agentId : '')
const hours = ref(RANGES.includes(Number(saved.hours)) ? Number(saved.hours) : 24)
const chartType = ref(CHART_KEYS.includes(String(saved.chartType)) ? String(saved.chartType) : 'line')
const restoredMetrics = Array.isArray(saved.selected)
  ? saved.selected.filter((key) => METRIC_KEYS.includes(key))
  : []
const selected = ref<string[]>(restoredMetrics.length ? restoredMetrics : ['cpu_pct', 'mem_pct'])
const points = ref<Array<Record<string, any>>>([])
const loading = ref(true)
const meta = ref<{ bucket_ms: number; samples: number }>({ bucket_ms: 0, samples: 0 })
let offLive: (() => void) | undefined
let reloadTimer: number | undefined

const selectedDefs = computed(() =>
  selected.value.map((k) => metrics.find((m) => m.key === k)).filter((m): m is MetricDef => Boolean(m)),
)

function persistView() {
  try {
    localStorage.setItem(
      STORAGE_KEY,
      JSON.stringify({
        agentId: agentId.value,
        hours: hours.value,
        chartType: chartType.value,
        selected: selected.value,
      }),
    )
  } catch {
    /* storage may be unavailable in private mode */
  }
}

watch([agentId, hours, chartType, selected], persistView, { deep: true })

const span = computed(() => hours.value * 3_600_000)
const bucket = computed(() => {
  const b = Math.max(60_000, Math.round((hours.value * 3_600_000) / 180))
  return Math.min(b, 86_400_000)
})

function toggleMetric(key: string) {
  if (selected.value.includes(key)) {
    if (selected.value.length === 1) return
    selected.value = selected.value.filter((k) => k !== key)
  } else {
    selected.value = [...selected.value, key]
  }
}

async function loadAgents() {
  try {
    const data = await api<{ agents: Agent[] }>('/agents')
    agents.value = data.agents
    if (agentId.value && !data.agents.some((a) => a.id === agentId.value)) {
      agentId.value = ''
    }
  } catch {
    /* ignore */
  }
}

async function load() {
  loading.value = true
  try {
    let result: Array<Record<string, any>> = []
    if (agentId.value) {
      const data = await api<{ points: Array<Record<string, any>>; bucket_ms: number }>(`/agents/${agentId.value}/metrics?hours=${hours.value}&bucket_ms=${bucket.value}&limit=1500`)
      result = data.points || []
      meta.value = { bucket_ms: data.bucket_ms || bucket.value, samples: result.length }
    } else {
      const data = await api<{ series: Array<Record<string, any>>; summary: { samples: number } }>(`/dashboard?hours=${hours.value}`)
      result = data.series || []
      meta.value = { bucket_ms: 0, samples: result.length }
    }
    points.value = result.filter((p) => p && p.ts)
  } catch (e: any) {
    toast(e?.message || 'Failed to load analysis data', 'error')
  } finally {
    loading.value = false
  }
}

function setHours(h: number) {
  hours.value = h
  load()
}

function labelTime(ts: number) {
  const d = new Date(ts)
  if (hours.value > 72) return d.toLocaleDateString([], { month: 'short', day: '2-digit' })
  return d.toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' })
}

const pieData = computed(() => {
  const def = selectedDefs.value[0]
  if (!def) return []
  return agents.value
    .map((a) => {
      const raw = (a as any)[def.key]
      return { name: a.name, value: typeof raw === 'number' ? Math.max(0, raw) : 0 }
    })
    .filter((d) => d.value > 0)
    .sort((a, b) => b.value - a.value)
})

const pieOption = computed(() => {
  const def = selectedDefs.value[0]
  const data = pieData.value
  return {
    color: SERIES_COLORS,
    backgroundColor: 'transparent',
    textStyle: { fontFamily: 'Inter, Segoe UI, sans-serif', color: COLORS.muted, fontSize: 11 },
    tooltip: {
      trigger: 'item',
      backgroundColor: 'rgba(5,20,31,0.95)',
      borderColor: 'rgba(185,228,232,0.22)',
      textStyle: { color: COLORS.ice, fontSize: 12 },
      formatter: (p: any) => `${p.marker} ${p.name}<br/><b>${def ? def.format(p.value) : p.value}</b> · ${p.percent}%`,
    },
    legend: { bottom: 4, icon: 'roundRect', itemWidth: 8, itemHeight: 8, textStyle: { color: COLORS.muted, fontSize: 11 } },
    series: [
      {
        name: def?.label || 'Latest value',
        type: 'pie',
        radius: ['44%', '70%'],
        center: ['50%', '46%'],
        padAngle: 2,
        itemStyle: { borderRadius: 4, borderColor: '#071b2b', borderWidth: 2 },
        label: { color: COLORS.ice, fontSize: 10.5, formatter: '{b}\n{d}%' },
        labelLine: { lineStyle: { color: 'rgba(185,228,232,0.2)' } },
        data,
      },
    ],
    graphic: data.length
      ? undefined
      : [{ type: 'text', left: 'center', top: 'middle', style: { text: 'No current values', fill: COLORS.faint, fontSize: 13 } }],
  }
})

const timeOption = computed(() => {
  const defs = selectedDefs.value
  const type = chartType.value
  const base = baseOption()
  const categories = points.value.map((p) => labelTime(Number(p.ts)))
  const tooltip = {
    ...base.tooltip,
    formatter: tooltipTimeFormatter(defs.map((d) => ({ valueFormatter: d.format }))),
  }

  if (type === 'bar') {
    return {
      ...base,
      tooltip,
      grid: { left: 100, right: 22, top: 36, bottom: 30 },
      xAxis: valueAxis(defs[0]?.unit || '', (v: number) => (defs[0] ? defs[0].format(v) : `${v}`)),
      yAxis: categoryAxis(categories),
      series: defs.map((d) => barSeries(d.short, points.value.map((p) => p[d.key]), d.color, 0, true)),
    }
  }

  if (type === 'column') {
    return {
      ...base,
      tooltip,
      grid: { left: 48, right: 22, top: 36, bottom: 32 },
      xAxis: { ...categoryAxis(categories), axisLabel: { color: COLORS.faint, fontSize: 10.5, hideOverlap: true, rotate: categories.length > 40 ? 40 : 0 } },
      yAxis: valueAxis(defs[0]?.unit || '', (v: number) => (defs[0] ? defs[0].format(v) : `${v}`)),
      series: defs.map((d) => barSeries(d.short, points.value.map((p) => p[d.key]), d.color)),
    }
  }

  if (type === 'column-line') {
    const barDef = defs[0]
    const lineDef = defs[1] || defs[0]
    return {
      ...base,
      tooltip,
      grid: { left: 48, right: 52, top: 36, bottom: 32 },
      xAxis: { ...categoryAxis(categories), axisLabel: { color: COLORS.faint, fontSize: 10.5, hideOverlap: true, rotate: categories.length > 40 ? 40 : 0 } },
      yAxis: [
        valueAxis(barDef?.unit || '', (v: number) => (barDef ? barDef.format(v) : `${v}`)),
        valueAxis(lineDef?.unit || '', (v: number) => (lineDef ? lineDef.format(v) : `${v}`)),
      ],
      series: [
        barDef ? barSeries(barDef.short, points.value.map((p) => p[barDef.key]), barDef.color) : null,
        lineDef ? lineSeries(lineDef.short, points.value.map((p) => [p.ts, p[lineDef.key]]), lineDef.color, false, 1) : null,
      ].filter(Boolean),
    }
  }

  const isArea = type === 'area'
  return {
    ...base,
    tooltip,
    xAxis: timeAxis(span.value),
    yAxis: valueAxis(defs[0]?.unit || '', (v: number) => (defs[0] ? defs[0].format(v) : `${v}`)),
    series: defs.map((d) => lineSeries(d.short, points.value.map((p) => [p.ts, p[d.key]]), d.color, isArea)),
  }
})

const chartOption = computed(() => (chartType.value === 'pie' ? pieOption.value : timeOption.value))

const activeDef = computed(() => selectedDefs.value[0] || null)

const summary = computed(() => {
  const def = activeDef.value
  if (!def) return null
  const values = points.value.map((p) => p[def.key]).filter((v): v is number => typeof v === 'number')
  if (!values.length) return null
  const sum = values.reduce((a, b) => a + b, 0)
  return {
    mean: sum / values.length,
    max: Math.max(...values),
    min: Math.min(...values),
    last: values[values.length - 1],
  }
})

watch([agentId], () => load())

function scheduleReload() {
  clearTimeout(reloadTimer)
  reloadTimer = window.setTimeout(() => load(), 2000)
}

onMounted(() => {
  loadAgents()
  load()
  offLive = onLive((event) => {
    if (event.type === 'metrics' && (!agentId.value || event.agent_id === agentId.value)) scheduleReload()
  })
})
onBeforeUnmount(() => {
  offLive?.()
  clearTimeout(reloadTimer)
})
</script>

<template>
  <div>
    <div class="page-head">
      <div>
        <h1 class="page-title">Analysis studio</h1>
        <p class="page-sub">Build custom telemetry graphs from any metric — line, area, column, bar, pie or mixed column + line.</p>
      </div>
      <div class="page-actions">
        <span class="faint" style="font-size: 11px">View auto-saved</span>
        <button class="btn" @click="load"><Icon name="refresh" :size="15" /> Refresh</button>
      </div>
    </div>

    <div class="grid cols-4 mb">
      <div class="card" style="padding: 16px">
        <div class="field">
          <label class="label">Computer</label>
          <select v-model="agentId" class="select">
            <option value="">All agents (fleet aggregate)</option>
            <option v-for="a in agents" :key="a.id" :value="a.id">{{ a.name }} · {{ a.hostname }}</option>
          </select>
        </div>
      </div>
      <div class="card" style="padding: 16px">
        <div class="field">
          <label class="label">Time range</label>
          <div class="range-pills" style="width: 100%">
            <button v-for="r in [{ h: 1, l: '1H' }, { h: 6, l: '6H' }, { h: 24, l: '24H' }, { h: 168, l: '7D' }, { h: 720, l: '30D' }]" :key="r.h" class="range-pill" :class="{ active: hours === r.h }" style="flex: 1" @click="setHours(r.h)">{{ r.l }}</button>
          </div>
        </div>
      </div>
      <div class="card" style="padding: 16px">
        <div class="field">
          <label class="label">Chart type</label>
          <select v-model="chartType" class="select">
            <option v-for="t in chartTypes" :key="t.key" :value="t.key">{{ t.label }}</option>
          </select>
        </div>
      </div>
      <div class="card" style="padding: 16px">
        <div class="label">Data points</div>
        <div class="stat-value" style="font-size: 22px; margin-top: 8px">{{ fmtNumber(points.length) }}</div>
        <div class="stat-hint">{{ agentId ? 'per-agent series' : 'fleet aggregate' }} · {{ meta.samples || points.length }} buckets</div>
      </div>
    </div>

    <div class="grid cols-4 mb">
      <div class="card span-3">
        <div class="card-head">
          <div>
            <h3 class="card-title">{{ chartType === 'pie' ? `${activeDef?.label || 'Metric'} by computer` : `${selectedDefs.map((d) => d.label).join(' + ') || 'Select a metric'}` }}</h3>
            <p class="card-sub">{{ chartType === 'pie' ? 'Current value per enrolled machine' : `${agentId ? agents.find((a) => a.id === agentId)?.name : 'All agents'} · ${hours}h window` }}</p>
          </div>
          <div class="card-actions"><span class="badge badge-neutral">{{ chartTypes.find((t) => t.key === chartType)?.label }}</span></div>
        </div>
        <div class="card-body">
          <div v-if="loading" class="chart-empty"><span class="spinner"></span></div>
          <PhoenixChart v-else :option="chartOption" height="380px" />
        </div>
      </div>
      <div class="card">
        <div class="card-head"><div><h3 class="card-title">Metrics</h3><p class="card-sub">Pick one or more series</p></div></div>
        <div class="card-body" style="max-height: 420px; overflow: auto">
          <div class="legend-list">
            <button v-for="m in metrics" :key="m.key" class="legend-row" style="background: none; border: none; padding: 3px 0; cursor: pointer; text-align: left" :style="{ opacity: selected.includes(m.key) ? 1 : 0.45 }" @click="toggleMetric(m.key)">
              <span class="legend-swatch" :style="{ background: m.color }"></span>
              <span>{{ m.label }}</span>
              <span v-if="selected.includes(m.key)" class="badge badge-good" style="margin-left: auto">on</span>
            </button>
          </div>
          <div class="divider"></div>
          <div v-if="summary" class="kv" style="grid-template-columns: 1fr auto">
            <dt>Mean</dt><dd class="mono">{{ activeDef ? activeDef.format(summary.mean) : '—' }}</dd>
            <dt>Peak</dt><dd class="mono">{{ activeDef ? activeDef.format(summary.max) : '—' }}</dd>
            <dt>Minimum</dt><dd class="mono">{{ activeDef ? activeDef.format(summary.min) : '—' }}</dd>
            <dt>Latest</dt><dd class="mono">{{ activeDef ? activeDef.format(summary.last) : '—' }}</dd>
          </div>
          <div v-else class="faint" style="font-size: 12px">No samples in this window.</div>
          <p class="auth-note" style="margin-top: 14px">Tip: choose <strong>Column + line</strong> with two metrics to overlay a second metric on a right-hand axis.</p>
        </div>
      </div>
    </div>

    <div class="card flush">
      <div class="card-head" style="padding-bottom: 12px"><div><h3 class="card-title">Recent samples</h3><p class="card-sub">Latest 12 buckets in the selected window</p></div></div>
      <div class="table-wrap">
        <table class="data">
          <thead><tr><th>Time</th><th v-for="d in selectedDefs" :key="d.key">{{ d.label }}</th></tr></thead>
          <tbody>
            <tr v-if="!points.length"><td :colspan="selectedDefs.length + 1"><div class="empty">No data</div></td></tr>
            <tr v-for="p in points.slice(-12).reverse()" :key="p.ts">
              <td class="mono faint">{{ fmtTime(p.ts) }}</td>
              <td v-for="d in selectedDefs" :key="d.key" class="mono">{{ typeof p[d.key] === 'number' ? d.format(p[d.key]) : '—' }}</td>
            </tr>
          </tbody>
        </table>
      </div>
    </div>
  </div>
</template>
