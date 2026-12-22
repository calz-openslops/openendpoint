<script setup lang="ts">
import { computed, onMounted, ref } from 'vue'
import Icon from '../components/Icon.vue'
import PhoenixChart from '../components/PhoenixChart.vue'
import StatCard from '../components/StatCard.vue'
import { api, apiBlob, downloadBlob } from '../api'
import { toast } from '../toast'
import {
  baseOption, barSeries, lineSeries, categoryAxis, valueAxis, COLORS, SERIES_COLORS,
} from '../charts'
import { fmtEnergy, fmtNumber, fmtPct, fmtTemp, fmtW, money, fmtDate, fmtDateTime, fmtDuration, initials } from '../utils'
import type { Agent, PowerReport } from '../types'

const agents = ref<Agent[]>([])
const selectedAgents = ref<string[]>([])
const report = ref<PowerReport | null>(null)
const loading = ref(true)
const exporting = ref(false)
const preset = ref<'week' | 'month' | 'year' | 'custom'>('week')
const bucket = ref('')
const fromDate = ref('')
const toDate = ref('')

function toInputDate(date: Date) {
  const y = date.getFullYear()
  const m = String(date.getMonth() + 1).padStart(2, '0')
  const d = String(date.getDate()).padStart(2, '0')
  return `${y}-${m}-${d}`
}

function applyPreset(value: 'week' | 'month' | 'year' | 'custom') {
  preset.value = value
  const now = new Date()
  if (value === 'week') {
    const start = new Date(now)
    start.setDate(start.getDate() - 7)
    fromDate.value = toInputDate(start)
    toDate.value = toInputDate(now)
  } else if (value === 'month') {
    const start = new Date(now)
    start.setMonth(start.getMonth() - 1)
    fromDate.value = toInputDate(start)
    toDate.value = toInputDate(now)
  } else if (value === 'year') {
    const start = new Date(now)
    start.setFullYear(start.getFullYear() - 1)
    fromDate.value = toInputDate(start)
    toDate.value = toInputDate(now)
  }
  if (value !== 'custom') load()
}

const range = computed(() => {
  const from = fromDate.value ? new Date(`${fromDate.value}T00:00:00`).getTime() : Date.now() - 7 * 86_400_000
  const to = toDate.value ? new Date(`${toDate.value}T23:59:59.999`).getTime() : Date.now()
  return { from, to }
})

function query() {
  const q = new URLSearchParams({ from: String(range.value.from), to: String(range.value.to) })
  if (selectedAgents.value.length) q.set('agent_ids', selectedAgents.value.join(','))
  if (bucket.value) q.set('bucket', bucket.value)
  return q
}

async function loadAgents() {
  try {
    const data = await api<{ agents: Agent[] }>('/agents')
    agents.value = data.agents
  } catch {
    /* ignore */
  }
}

async function load() {
  loading.value = true
  try {
    report.value = await api<PowerReport>(`/reports/power?${query()}`)
  } catch (e: any) {
    toast(e?.message || 'Failed to build report', 'error')
  } finally {
    loading.value = false
  }
}

function toggleAgent(id: string) {
  selectedAgents.value = selectedAgents.value.includes(id)
    ? selectedAgents.value.filter((a) => a !== id)
    : [...selectedAgents.value, id]
  load()
}

function selectAllAgents() {
  selectedAgents.value = []
  load()
}

async function exportCsv() {
  exporting.value = true
  try {
    const blob = await apiBlob(`/reports/export?${query()}`)
    const name = `phoenix-power-${fromDate.value || 'start'}-${toDate.value || 'now'}.csv`
    downloadBlob(blob, name)
    toast('Report exported')
  } catch (e: any) {
    toast(e?.message || 'Export failed', 'error')
  } finally {
    exporting.value = false
  }
}

const bucketLabel = computed(() => report.value?.bucket_label || 'auto')

function bucketTime(ts: number) {
  const d = new Date(ts)
  const label = bucketLabel.value
  if (label === 'month') return d.toLocaleDateString([], { month: 'short', year: '2-digit' })
  if (label === 'week') return d.toLocaleDateString([], { month: 'short', day: '2-digit' })
  if (label === 'day') return d.toLocaleDateString([], { month: 'short', day: '2-digit' })
  return d.toLocaleString([], { month: 'short', day: '2-digit', hour: '2-digit' })
}

function categoryTooltip(formatters: Array<(v: number) => string>) {
  return (params: any) => {
    const list = Array.isArray(params) ? params : [params]
    if (!list.length) return ''
    const time = list[0]?.axisValueLabel || ''
    const rows = list
      .map((p: any, i: number) => {
        const raw = Array.isArray(p.value) ? p.value[p.value.length - 1] : p.value
        const value = typeof raw === 'number' ? raw : Number(raw)
        const fmt = formatters[i] || ((v: number) => `${v}`)
        return `<div style="display:flex;justify-content:space-between;gap:22px;margin-top:4px"><span>${p.marker} ${p.seriesName}</span><b style="font-family:monospace">${Number.isFinite(value) ? fmt(value) : '—'}</b></div>`
      })
      .join('')
    return `<div style="font-size:11px;color:#8fb3bd">${time}</div>${rows}`
  }
}

function printReport() {
  window.print()
}

const energyOption = computed(() => {
  const series = report.value?.series || []
  const currency = report.value?.currency || 'USD'
  const labels = series.map((p) => bucketTime(p.ts))
  return {
    ...baseOption(),
    tooltip: {
      ...baseOption().tooltip,
      formatter: categoryTooltip([
        (v: number) => fmtEnergy(v),
        (v: number) => money(v, currency),
      ]),
    },
    grid: { left: 50, right: 54, top: 36, bottom: 34 },
    xAxis: { ...categoryAxis(labels), axisLabel: { color: COLORS.faint, fontSize: 10.5, hideOverlap: true, rotate: labels.length > 32 ? 40 : 0 } },
    yAxis: [
      valueAxis('kWh', (v: number) => (v >= 1 ? `${v.toFixed(1)}` : `${(v * 1000).toFixed(0)}Wh`)),
      valueAxis(currency, (v: number) => `${currency === 'USD' ? '$' : ''}${v.toFixed(2)}`),
    ],
    series: [
      barSeries('Energy', series.map((p) => p.kwh), COLORS.teal),
      lineSeries('Cost', series.map((p) => p.cost), COLORS.warn, false, 1),
    ],
  }
})

const powerOption = computed(() => {
  const series = report.value?.series || []
  const labels = series.map((p) => bucketTime(p.ts))
  return {
    ...baseOption(),
    tooltip: { ...baseOption().tooltip, formatter: categoryTooltip([fmtW, fmtW, fmtW]) },
    grid: { left: 48, right: 20, top: 36, bottom: 34 },
    xAxis: { ...categoryAxis(labels), axisLabel: { color: COLORS.faint, fontSize: 10.5, hideOverlap: true, rotate: labels.length > 32 ? 40 : 0 } },
    yAxis: valueAxis('Watts', (v: number) => `${v}W`),
    series: [
      barSeries('System mean', series.map((p) => p.system_mean_w), COLORS.teal),
      lineSeries('CPU mean', series.map((p) => p.cpu_mean_w), COLORS.ice),
      lineSeries('GPU mean', series.map((p) => p.gpu_mean_w), COLORS.security),
    ],
  }
})

const agentPieOption = computed(() => {
  const rows = report.value?.agents || []
  return {
    color: SERIES_COLORS,
    backgroundColor: 'transparent',
    textStyle: { fontFamily: 'Inter, Segoe UI, sans-serif', color: COLORS.muted, fontSize: 11 },
    tooltip: {
      trigger: 'item',
      backgroundColor: 'rgba(5,20,31,0.95)',
      borderColor: 'rgba(185,228,232,0.22)',
      textStyle: { color: COLORS.ice, fontSize: 12 },
      formatter: (p: any) => `${p.marker} ${p.name}<br/><b>${fmtEnergy(p.value)}</b> · ${p.percent}%`,
    },
    legend: { bottom: 0, icon: 'roundRect', itemWidth: 8, itemHeight: 8, textStyle: { color: COLORS.muted, fontSize: 11 } },
    series: [
      {
        name: 'Energy share',
        type: 'pie',
        radius: ['44%', '70%'],
        center: ['50%', '45%'],
        padAngle: 2,
        itemStyle: { borderRadius: 4, borderColor: '#071b2b', borderWidth: 2 },
        label: { color: COLORS.ice, fontSize: 10.5, formatter: '{b}\n{d}%' },
        labelLine: { lineStyle: { color: 'rgba(185,228,232,0.2)' } },
        data: rows.map((r) => ({ name: r.name, value: r.total_kwh })),
      },
    ],
    graphic: rows.length ? undefined : [{ type: 'text', left: 'center', top: 'middle', style: { text: 'No energy data in range', fill: COLORS.faint, fontSize: 13 } }],
  }
})

onMounted(() => {
  applyPreset('week')
  loadAgents()
})
</script>

<template>
  <div>
    <div class="page-head">
      <div>
        <h1 class="page-title">Energy reports</h1>
        <p class="page-sub">
          Individual and fleet power consumption, mean CPU/GPU/system wattage and electricity cost.
          <span v-if="report" class="faint"> Rate {{ report.electricity_rate }} {{ report.currency }}/kWh.</span>
        </p>
      </div>
      <div class="page-actions no-print">
        <button class="btn" @click="load"><Icon name="refresh" :size="15" /> Rebuild</button>
        <button class="btn" @click="exportCsv" :disabled="exporting"><span v-if="exporting" class="spinner"></span><Icon v-else name="download" :size="15" /> Export CSV</button>
        <button class="btn btn-primary" @click="printReport"><Icon name="file" :size="15" /> Print / PDF</button>
      </div>
    </div>

    <div class="card mb no-print">
      <div class="card-body">
        <div class="grid cols-4">
          <div class="field">
            <label class="label">Report period</label>
            <div class="range-pills">
              <button v-for="p in [{ k: 'week', l: 'Weekly' }, { k: 'month', l: 'Monthly' }, { k: 'year', l: 'Yearly' }, { k: 'custom', l: 'Custom' }]" :key="p.k" class="range-pill" :class="{ active: preset === p.k }" @click="applyPreset(p.k as any)">{{ p.l }}</button>
            </div>
          </div>
          <div class="field">
            <label class="label">From</label>
            <input v-model="fromDate" type="date" class="input" @change="preset = 'custom'" />
          </div>
          <div class="field">
            <label class="label">To</label>
            <input v-model="toDate" type="date" class="input" @change="preset = 'custom'" />
          </div>
          <div class="field">
            <label class="label">Bucket</label>
            <select v-model="bucket" class="select" @change="load">
              <option value="">Auto ({{ bucketLabel }})</option>
              <option value="hour">Hourly</option>
              <option value="day">Daily</option>
              <option value="week">Weekly</option>
              <option value="month">Monthly</option>
            </select>
          </div>
        </div>
        <div class="divider"></div>
        <div class="between wrap" style="gap: 12px">
          <div class="field" style="flex: 1; min-width: 260px">
            <label class="label">Selected computers</label>
            <div class="inline wrap">
              <button class="chip" :class="{ active: !selectedAgents.length }" @click="selectAllAgents">All computers</button>
              <button v-for="a in agents" :key="a.id" class="chip" :class="{ active: selectedAgents.includes(a.id) }" @click="toggleAgent(a.id)">
                <span class="status-dot" :class="{ online: a.online }"></span>{{ a.name }}
              </button>
            </div>
          </div>
          <div class="right">
            <div class="faint" style="font-size: 11px">Window</div>
            <div class="mono" style="font-size: 12px">{{ fmtDate(range.from) }} → {{ fmtDate(range.to) }}</div>
          </div>
        </div>
      </div>
    </div>

    <div v-if="loading" class="loading-page"><span class="spinner" style="width: 26px; height: 26px"></span> Building report…</div>

    <template v-else-if="report">
      <div class="grid cols-5 mb">
        <StatCard label="Total energy" :value="fmtEnergy(report.totals.kwh)" icon="bolt" tone="warn" :hint="`${fmtNumber(report.totals.samples)} samples · ${report.totals.agents} computers`" />
        <StatCard label="Total cost" :value="money(report.totals.cost, report.currency)" icon="power" tone="good" :hint="`at ${report.electricity_rate} ${report.currency}/kWh`" />
        <StatCard label="Mean system power" :value="fmtW(report.overall.system_mean_w)" icon="activity" :hint="`Peak ${fmtW(report.overall.system_peak_w)}`" />
        <StatCard label="Mean CPU / GPU" :value="`${fmtW(report.overall.cpu_mean_w)} / ${fmtW(report.overall.gpu_mean_w)}`" icon="cpu" :hint="`CPU ${fmtPct(report.overall.cpu_pct_mean)} · GPU temp ${fmtTemp(report.overall.gpu_temp_max)}`" />
        <StatCard label="Logged runtime" :value="fmtDuration(report.overall.runtime_seconds)" icon="clock" :hint="`${fmtEnergy(report.totals.cpu_kwh)} CPU · ${fmtEnergy(report.totals.gpu_kwh)} GPU`" />
      </div>

      <div class="grid cols-3 mb">
        <div class="card span-2">
          <div class="card-head"><div><h3 class="card-title">Energy &amp; cost over time</h3><p class="card-sub">Consumption per {{ bucketLabel }} bucket with electricity cost overlay</p></div><div class="card-actions"><span class="badge badge-neutral">{{ bucketLabel }}</span></div></div>
          <div class="card-body"><PhoenixChart :option="energyOption" height="320px" /></div>
        </div>
        <div class="card">
          <div class="card-head"><div><h3 class="card-title">Energy share</h3><p class="card-sub">Distribution between selected computers</p></div></div>
          <div class="card-body"><PhoenixChart :option="agentPieOption" height="320px" /></div>
        </div>
      </div>

      <div class="card mb">
        <div class="card-head"><div><h3 class="card-title">Mean power by computer</h3><p class="card-sub">System, CPU and GPU averages across the report window</p></div></div>
        <div class="card-body"><PhoenixChart :option="powerOption" height="280px" /></div>
      </div>

      <div class="card flush mb">
        <div class="card-head" style="padding-bottom: 12px">
          <div><h3 class="card-title">Per-computer breakdown</h3><p class="card-sub">Individual power usage and cost. Generated {{ fmtDateTime(Date.now()) }}.</p></div>
          <div class="card-actions"><span class="badge badge-neutral">{{ report.currency }}</span></div>
        </div>
        <div class="table-wrap">
          <table class="data">
            <thead>
              <tr><th>Computer</th><th>Samples</th><th>Runtime</th><th>CPU mean</th><th>GPU mean</th><th>System mean</th><th>Peak</th><th>CPU kWh</th><th>GPU kWh</th><th>Total kWh</th><th>Cost</th><th>CPU %</th><th>CPU temp</th><th>FPS</th></tr>
            </thead>
            <tbody>
              <tr v-if="!report.agents.length"><td colspan="14"><div class="empty"><Icon name="chart" /> No telemetry in this period. Select another range or enroll an agent.</div></td></tr>
              <tr v-for="a in report.agents" :key="a.agent_id">
                <td><div class="agent-cell"><div class="agent-avatar">{{ initials(a.name) }}</div><div><div class="cell-main">{{ a.name }}</div><div class="cell-sub">{{ a.hostname }}</div></div></div></td>
                <td class="num faint">{{ fmtNumber(a.samples) }}</td>
                <td class="num faint">{{ fmtDuration(a.runtime_seconds) }}</td>
                <td class="num">{{ fmtW(a.cpu_power_mean_w) }}</td>
                <td class="num">{{ fmtW(a.gpu_power_mean_w) }}</td>
                <td class="num" style="font-weight: 700; color: var(--ice)">{{ fmtW(a.system_power_mean_w) }}</td>
                <td class="num faint">{{ fmtW(a.system_power_peak_w) }}</td>
                <td class="num">{{ fmtEnergy(a.cpu_kwh) }}</td>
                <td class="num">{{ fmtEnergy(a.gpu_kwh) }}</td>
                <td class="num" style="font-weight: 700">{{ fmtEnergy(a.total_kwh) }}</td>
                <td class="num" style="color: var(--good)">{{ money(a.cost, report.currency) }}</td>
                <td class="num faint">{{ fmtPct(a.cpu_pct_mean) }}</td>
                <td class="num faint">{{ fmtTemp(a.cpu_temp_max) }}</td>
                <td class="num faint">{{ a.fps_avg_mean ? `${a.fps_avg_mean.toFixed(0)} / ${a.fps_low1?.toFixed(0) ?? '—'}` : '—' }}</td>
              </tr>
            </tbody>
            <tfoot v-if="report.agents.length">
              <tr style="border-top: 1px solid var(--line-strong)">
                <td class="cell-main">Fleet total</td>
                <td class="num">{{ fmtNumber(report.totals.samples) }}</td>
                <td class="num">—</td>
                <td class="num">{{ fmtW(report.overall.cpu_mean_w) }}</td>
                <td class="num">{{ fmtW(report.overall.gpu_mean_w) }}</td>
                <td class="num">{{ fmtW(report.overall.system_mean_w) }}</td>
                <td class="num">{{ fmtW(report.overall.system_peak_w) }}</td>
                <td class="num">{{ fmtEnergy(report.totals.cpu_kwh) }}</td>
                <td class="num">{{ fmtEnergy(report.totals.gpu_kwh) }}</td>
                <td class="num" style="color: var(--ice); font-weight: 800">{{ fmtEnergy(report.totals.kwh) }}</td>
                <td class="num" style="color: var(--good); font-weight: 800">{{ money(report.totals.cost, report.currency) }}</td>
                <td colspan="3"></td>
              </tr>
            </tfoot>
          </table>
        </div>
      </div>

      <div class="card">
        <div class="card-body">
          <div class="between wrap">
            <div>
              <div class="card-title">Report notes</div>
              <p class="card-sub" style="max-width: 780px; margin-top: 6px">
                Energy is integrated from system wattage samples using the elapsed time between readings, capping gaps at 5 minutes so
                agent outages do not inflate totals. When CPU or GPU hardware counters are unavailable, wattage is estimated from
                configurable TDP values; estimates are marked in each sample's power source.
              </p>
            </div>
            <div class="right faint" style="font-size: 11px">
              <div>Range {{ fmtDate(report.range.from) }} → {{ fmtDate(report.range.to) }}</div>
              <div>{{ report.agents.length }} computers · {{ report.totals.samples }} samples</div>
            </div>
          </div>
        </div>
      </div>
    </template>
  </div>
</template>
