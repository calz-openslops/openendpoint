<script setup lang="ts">
import { computed, onMounted, ref } from 'vue'
import { useRouter } from 'vue-router'
import Icon from '../components/Icon.vue'
import EndpointChart from '../components/EndpointChart.vue'
import StatCard from '../components/StatCard.vue'
import ToolTabs from '../components/ToolTabs.vue'
import { api, apiBlob, downloadBlob } from '../api'
import { findToolById } from '../tools'
import { toast } from '../toast'
import { baseOption, barSeries, lineSeries, categoryAxis, valueAxis, getPalette } from '../charts'
import { theme } from '../theme'
import { fmtEnergy, fmtNumber, fmtW, money, fmtDate, fmtDateTime, fmtDuration, initials } from '../utils'
import type { PowerReport } from '../types'

type Mode = 'month' | 'quarter' | 'custom'

const router = useRouter()
const toolTabs = findToolById('tool6')?.tabs || []
const report = ref<PowerReport | null>(null)
const loading = ref(true)
const exporting = ref(false)

const mode = ref<Mode>('month')
const selectedMonth = ref(toMonthStr(new Date()))
const fromDate = ref('')
const toDate = ref('')

function toMonthStr(d: Date) {
  return `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, '0')}`
}

function toInputDate(d: Date) {
  return `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, '0')}-${String(d.getDate()).padStart(2, '0')}`
}

function monthBounds(ym: string) {
  const [yStr, mStr] = ym.split('-')
  const y = Number(yStr) || new Date().getFullYear()
  const m = (Number(mStr) || 1) - 1
  const start = new Date(y, m, 1, 0, 0, 0, 0)
  const end = new Date(y, m + 1, 0, 23, 59, 59, 999)
  return { from: start.getTime(), to: Math.min(end.getTime(), Date.now()) }
}

const range = computed(() => {
  if (mode.value === 'month') {
    const b = monthBounds(selectedMonth.value)
    // If user picks a future month, keep start < end gracefully
    return b.to > b.from ? b : { from: b.from, to: b.from + 86_400_000 }
  }
  if (mode.value === 'quarter') {
    const now = new Date()
    const start = new Date(now.getFullYear(), now.getMonth() - 2, 1, 0, 0, 0, 0)
    return { from: start.getTime(), to: now.getTime() }
  }
  const from = fromDate.value ? new Date(`${fromDate.value}T00:00:00`).getTime() : Date.now() - 30 * 86_400_000
  const to = toDate.value ? new Date(`${toDate.value}T23:59:59.999`).getTime() : Date.now()
  return { from, to: Math.max(to, from + 3_600_000) }
})

const periodLabel = computed(() => {
  if (mode.value === 'month') {
    const [y, m] = selectedMonth.value.split('-').map(Number)
    if (y && m) {
      return new Date(y, m - 1, 1).toLocaleDateString([], { month: 'long', year: 'numeric' })
    }
  }
  if (mode.value === 'quarter') return 'Last 3 Months'
  return `${fmtDate(range.value.from)} → ${fmtDate(range.value.to)}`
})

function selectThisMonth() {
  mode.value = 'month'
  selectedMonth.value = toMonthStr(new Date())
  load()
}

function selectLastMonth() {
  mode.value = 'month'
  const d = new Date()
  d.setMonth(d.getMonth() - 1)
  selectedMonth.value = toMonthStr(d)
  load()
}

function stepMonth(delta: number) {
  mode.value = 'month'
  const [y, m] = selectedMonth.value.split('-').map(Number)
  const d = new Date(y || new Date().getFullYear(), (m || 1) - 1 + delta, 1)
  selectedMonth.value = toMonthStr(d)
  load()
}

function selectQuarter() {
  mode.value = 'quarter'
  load()
}

function openCustom() {
  mode.value = 'custom'
  if (!fromDate.value || !toDate.value) {
    const now = new Date()
    const start = new Date(now.getFullYear(), now.getMonth(), 1)
    fromDate.value = toInputDate(start)
    toDate.value = toInputDate(now)
  }
}

function queryParams() {
  const q = new URLSearchParams({
    from: String(range.value.from),
    to: String(range.value.to),
    bucket: mode.value === 'quarter' ? 'week' : 'day',
  })
  return q
}

async function load() {
  loading.value = true
  try {
    report.value = await api<PowerReport>(`/reports/power?${queryParams()}`)
  } catch (e: any) {
    toast(e?.message || 'Failed to generate organization energy report', 'error')
  } finally {
    loading.value = false
  }
}

async function exportCsv() {
  exporting.value = true
  try {
    const blob = await apiBlob(`/reports/export?${queryParams()}`)
    const tag = mode.value === 'month' ? selectedMonth.value : `${fromDate.value || 'start'}-${toDate.value || 'now'}`
    downloadBlob(blob, `openendpoint-org-energy-${tag}.csv`)
    toast('Organization energy report exported')
  } catch (e: any) {
    toast(e?.message || 'Export failed', 'error')
  } finally {
    exporting.value = false
  }
}

function printReport() {
  window.print()
}

function bucketTime(ts: number) {
  const d = new Date(ts)
  return d.toLocaleDateString([], { month: 'short', day: '2-digit' })
}

function sharePct(kwh: number) {
  const total = report.value?.totals.kwh || 0
  if (total <= 0) return 0
  return (kwh / total) * 100
}

const energyOption = computed(() => {
  void theme.mode
  const c = getPalette()
  const series = report.value?.series || []
  const currency = report.value?.currency || 'USD'
  const labels = series.map((p) => bucketTime(p.ts))
  return {
    ...baseOption(),
    tooltip: {
      ...baseOption().tooltip,
      formatter: (params: any) => {
        const list = Array.isArray(params) ? params : [params]
        if (!list.length) return ''
        const label = list[0]?.axisValueLabel || ''
        const rows = list
          .map((p: any, idx: number) => {
            const v = Number(Array.isArray(p.value) ? p.value[p.value.length - 1] : p.value)
            const formatted = idx === 0 ? fmtEnergy(v) : money(v, currency)
            return `<div style="display:flex;justify-content:space-between;gap:20px;margin-top:4px"><span>${p.marker} ${p.seriesName}</span><b style="font-family:monospace">${Number.isFinite(v) ? formatted : '—'}</b></div>`
          })
          .join('')
        return `<div style="font-size:11px;color:${c.muted}">${label}</div>${rows}`
      },
    },
    grid: { left: 50, right: 56, top: 36, bottom: 32 },
    xAxis: {
      ...categoryAxis(labels),
      axisLabel: { color: c.faint, fontSize: 10.5, hideOverlap: true },
    },
    yAxis: [
      valueAxis('kWh', (v: number) => (v >= 1 ? `${v.toFixed(1)}` : `${(v * 1000).toFixed(0)}Wh`)),
      valueAxis(currency, (v: number) => `${currency === 'USD' ? '$' : ''}${v.toFixed(2)}`),
    ],
    series: [
      barSeries('Organization kWh', series.map((p) => p.kwh), c.primary),
      lineSeries('Cost', series.map((p) => p.cost), c.secondary, false, 1),
    ],
  }
})

onMounted(load)
</script>

<template>
  <div>
    <div class="page-head">
      <div>
        <h1 class="page-title">Monthly Organization Energy</h1>
        <p class="page-sub">
          Total power consumption and electricity cost across all enrolled computers — {{ periodLabel }}.
        </p>
      </div>
      <div class="page-actions no-print">
        <button class="btn" @click="load"><Icon name="refresh" :size="15" /> Refresh</button>
        <button class="btn" :disabled="exporting || !report" @click="exportCsv">
          <span v-if="exporting" class="spinner"></span>
          <Icon v-else name="download" :size="15" /> Export CSV
        </button>
        <button class="btn btn-primary" :disabled="!report" @click="printReport">
          <Icon name="file" :size="15" /> Print / PDF
        </button>
      </div>
    </div>

    <ToolTabs :tabs="toolTabs" class="no-print" />

    <!-- Simple Month & Period Controls -->
    <div class="card mb no-print">
      <div class="card-body between wrap" style="gap: 14px">
        <div class="inline wrap" style="gap: 8px">
          <button class="btn btn-icon btn-sm" title="Previous month" @click="stepMonth(-1)">
            <Icon name="chevronLeft" :size="15" />
          </button>
          <input
            v-model="selectedMonth"
            type="month"
            class="input"
            style="width: 170px"
            @change="mode = 'month'; load()"
          />
          <button class="btn btn-icon btn-sm" title="Next month" @click="stepMonth(1)">
            <Icon name="chevronRight" :size="15" />
          </button>

          <div class="range-pills" style="margin-left: 4px">
            <button class="range-pill" :class="{ active: mode === 'month' && selectedMonth === toMonthStr(new Date()) }" @click="selectThisMonth">This Month</button>
            <button class="range-pill" @click="selectLastMonth">Last Month</button>
            <button class="range-pill" :class="{ active: mode === 'quarter' }" @click="selectQuarter">3 Months</button>
            <button class="range-pill" :class="{ active: mode === 'custom' }" @click="openCustom">Custom</button>
          </div>
        </div>

        <div v-if="mode === 'custom'" class="inline wrap" style="gap: 8px">
          <input v-model="fromDate" type="date" class="input" style="width: 150px" />
          <span class="faint">to</span>
          <input v-model="toDate" type="date" class="input" style="width: 150px" />
          <button class="btn btn-sm btn-primary" @click="load">Apply</button>
        </div>
        <div v-else class="faint mono" style="font-size: 12px">
          {{ fmtDate(range.from) }} → {{ fmtDate(range.to) }}
        </div>
      </div>
    </div>

    <div v-if="loading" class="loading-page">
      <span class="spinner" style="width: 24px; height: 24px"></span> Generating monthly energy report…
    </div>

    <template v-else-if="report">
      <div class="grid cols-4 mb">
        <StatCard
          label="Organization Energy"
          :value="fmtEnergy(report.totals.kwh)"
          icon="bolt"
          tone="warn"
          :hint="`${report.totals.agents} computers · ${fmtNumber(report.totals.samples)} samples`"
        />
        <StatCard
          label="Total Cost"
          :value="money(report.totals.cost, report.currency)"
          icon="power"
          tone="good"
          :hint="`at ${report.electricity_rate} ${report.currency}/kWh`"
        />
        <StatCard
          label="Average Power"
          :value="fmtW(report.overall.system_mean_w)"
          icon="activity"
          :hint="`Peak ${fmtW(report.overall.system_peak_w)}`"
        />
        <StatCard
          label="Logged Runtime"
          :value="fmtDuration(report.overall.runtime_seconds)"
          icon="clock"
          :hint="`${fmtEnergy(report.totals.cpu_kwh)} CPU · ${fmtEnergy(report.totals.gpu_kwh)} GPU`"
        />
      </div>

      <div class="card mb">
        <div class="card-head">
          <div>
            <h3 class="card-title">Energy &amp; Cost Over Time</h3>
            <p class="card-sub">Combined consumption for all computers ({{ periodLabel }})</p>
          </div>
          <div class="card-actions">
            <span class="badge badge-neutral">{{ report.bucket_label }}</span>
          </div>
        </div>
        <div class="card-body">
          <EndpointChart :option="energyOption" height="290px" />
        </div>
      </div>

      <div class="card flush">
        <div class="card-head" style="padding-bottom: 12px">
          <div>
            <h3 class="card-title">Consumption by Computer</h3>
            <p class="card-sub">Click any computer to inspect its live performance in Tool 1. Generated {{ fmtDateTime(Date.now()) }}.</p>
          </div>
          <div class="card-actions">
            <span class="badge badge-neutral">{{ report.currency }}</span>
          </div>
        </div>
        <div class="table-wrap">
          <table class="data">
            <thead>
              <tr>
                <th>Computer</th>
                <th class="num">Runtime</th>
                <th class="num">Avg Power</th>
                <th class="num">Peak Power</th>
                <th class="num">Energy</th>
                <th class="num">Share</th>
                <th class="num">Cost</th>
              </tr>
            </thead>
            <tbody>
              <tr v-if="!report.agents.length">
                <td colspan="7">
                  <div class="empty">
                    <Icon name="bolt" />
                    <div>No energy telemetry recorded for {{ periodLabel }}.</div>
                  </div>
                </td>
              </tr>
              <tr
                v-for="a in report.agents"
                :key="a.agent_id"
                class="pointer"
                @click="router.push(`/tools/hardware/${a.agent_id}`)"
              >
                <td>
                  <div class="agent-cell">
                    <div class="agent-avatar">{{ initials(a.name) }}</div>
                    <div>
                      <div class="cell-main">{{ a.name }}</div>
                      <div class="cell-sub">{{ a.hostname }}</div>
                    </div>
                  </div>
                </td>
                <td class="num faint">{{ fmtDuration(a.runtime_seconds) }}</td>
                <td class="num">{{ fmtW(a.system_power_mean_w) }}</td>
                <td class="num faint">{{ fmtW(a.system_power_peak_w) }}</td>
                <td class="num" style="font-weight: 700">{{ fmtEnergy(a.total_kwh) }}</td>
                <td class="num faint">{{ sharePct(a.total_kwh).toFixed(1) }}%</td>
                <td class="num" style="color: var(--accent-ink); font-weight: 600">{{ money(a.cost, report.currency) }}</td>
              </tr>
            </tbody>
            <tfoot v-if="report.agents.length">
              <tr style="border-top: 1px solid var(--line-strong)">
                <td class="cell-main">Organization Total ({{ report.agents.length }} computers)</td>
                <td class="num faint">{{ fmtDuration(report.overall.runtime_seconds) }}</td>
                <td class="num">{{ fmtW(report.overall.system_mean_w) }}</td>
                <td class="num">{{ fmtW(report.overall.system_peak_w) }}</td>
                <td class="num" style="color: var(--primary-ink); font-weight: 800">{{ fmtEnergy(report.totals.kwh) }}</td>
                <td class="num">100%</td>
                <td class="num" style="color: var(--accent-ink); font-weight: 800">{{ money(report.totals.cost, report.currency) }}</td>
              </tr>
            </tfoot>
          </table>
        </div>
      </div>
    </template>
  </div>
</template>
