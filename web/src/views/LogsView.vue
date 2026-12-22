<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import Icon from '../components/Icon.vue'
import SeverityBadge from '../components/SeverityBadge.vue'
import { api } from '../api'
import { toast, copyText } from '../toast'
import { onLive } from '../live'
import { fmtDateTime, relative, fmtNumber, initials } from '../utils'
import type { Agent, LogEntry } from '../types'

const route = useRoute()
const router = useRouter()
const logs = ref<LogEntry[]>([])
const agents = ref<Agent[]>([])
const total = ref(0)
const page = ref(1)
const pageSize = 50
const loading = ref(true)
const search = ref('')
const severity = ref('')
const category = ref('')
const agentId = ref(typeof route.query.agent_id === 'string' ? route.query.agent_id : '')
const rangeHours = ref(168)
const counts = ref<Record<string, number>>({})
let offLive: (() => void) | undefined
let searchTimer: number | undefined

const severities = [
  { key: '', label: 'All' },
  { key: 'security', label: 'Security' },
  { key: 'critical', label: 'Critical' },
  { key: 'error', label: 'Error' },
  { key: 'warning', label: 'Warning' },
  { key: 'info', label: 'Info' },
]

const categories = ['', 'auth', 'system', 'application', 'security', 'defender', 'audit']

const totalPages = computed(() => Math.max(1, Math.ceil(total.value / pageSize)))
const rangeFrom = computed(() => (rangeHours.value > 0 ? Date.now() - rangeHours.value * 3_600_000 : undefined))

const totalCount = computed(() => Object.values(counts.value).reduce((a, b) => a + b, 0))

async function load() {
  loading.value = true
  try {
    const q = new URLSearchParams({ page: String(page.value), page_size: String(pageSize) })
    if (severity.value) q.set('severity', severity.value)
    if (category.value) q.set('category', category.value)
    if (agentId.value) q.set('agent_id', agentId.value)
    if (search.value.trim()) q.set('q', search.value.trim())
    if (rangeFrom.value) q.set('from', String(rangeFrom.value))
    const data = await api<{ logs: LogEntry[]; total: number; counts: Record<string, number> }>(`/logs?${q}`)
    logs.value = data.logs
    total.value = data.total
    counts.value = data.counts || {}
  } catch (e: any) {
    toast(e?.message || 'Failed to load logs', 'error')
  } finally {
    loading.value = false
  }
}

async function loadAgents() {
  try {
    const data = await api<{ agents: Agent[] }>('/agents')
    agents.value = data.agents
  } catch {
    /* ignore */
  }
}

function applyFilter() {
  page.value = 1
  load()
}

function setSeverity(key: string) {
  severity.value = key
  applyFilter()
}

function setRange(hours: number) {
  rangeHours.value = hours
  applyFilter()
}

function go(target: number) {
  if (target < 1 || target > totalPages.value) return
  page.value = target
  load()
}

function clearFilters() {
  search.value = ''
  severity.value = ''
  category.value = ''
  agentId.value = ''
  rangeHours.value = 168
  page.value = 1
  if (route.query.agent_id) router.replace('/logs')
  load()
}

watch(search, () => {
  clearTimeout(searchTimer)
  searchTimer = window.setTimeout(applyFilter, 350)
})
watch([category, agentId], applyFilter)
watch(
  () => route.query.agent_id,
  (value) => {
    if (typeof value === 'string') {
      agentId.value = value
      applyFilter()
    }
  },
)

function scheduleReload() {
  window.clearTimeout(searchTimer)
  searchTimer = window.setTimeout(() => load(), 1500)
}

onMounted(() => {
  loadAgents()
  load()
  offLive = onLive((event) => {
    if (event.type === 'log') scheduleReload()
  })
})
onBeforeUnmount(() => {
  offLive?.()
  clearTimeout(searchTimer)
})

function severityClass(key: string) {
  return key ? `badge-${key}` : 'badge-neutral'
}
</script>

<template>
  <div>
    <div class="page-head">
      <div>
        <h1 class="page-title">Security &amp; logs</h1>
        <p class="page-sub">Authentication events, suspicious activity, application errors and system warnings.</p>
      </div>
      <div class="page-actions">
        <div class="range-pills">
          <button v-for="r in [{ h: 24, l: '24H' }, { h: 168, l: '7D' }, { h: 720, l: '30D' }, { h: 0, l: 'All' }]" :key="r.h" class="range-pill" :class="{ active: rangeHours === r.h }" @click="setRange(r.h)">{{ r.l }}</button>
        </div>
        <button class="btn" @click="load"><Icon name="refresh" :size="15" /> Refresh</button>
      </div>
    </div>

    <div class="grid cols-5 mb">
      <div v-for="s in severities.slice(1)" :key="s.key" class="card stat pointer" @click="setSeverity(severity === s.key ? '' : s.key)" :style="severity === s.key ? { borderColor: 'rgba(35,164,184,.55)' } : {}">
        <div class="stat-top"><span class="stat-icon" :class="`badge-${s.key}`" style="width: 24px; height: 24px"><Icon :name="s.key === 'security' ? 'shield' : 'alert'" :size="12" /></span><span>{{ s.label }}</span></div>
        <div class="stat-value">{{ fmtNumber(counts[s.key] || 0) }}</div>
        <div class="stat-hint">in selected range</div>
      </div>
    </div>

    <div class="card flush">
      <div class="card-head" style="padding-bottom: 14px">
        <div class="toolbar" style="width: 100%">
          <div class="search-box"><Icon name="search" /><input v-model="search" class="input" placeholder="Search message or source…" /></div>
          <select v-model="category" class="select" style="width: 150px"><option value="">All categories</option><option v-for="c in categories.slice(1)" :key="c" :value="c">{{ c }}</option></select>
          <select v-model="agentId" class="select" style="width: 180px"><option value="">All agents</option><option v-for="a in agents" :key="a.id" :value="a.id">{{ a.name }}</option></select>
          <button v-if="severity || category || agentId || search" class="btn btn-sm" @click="clearFilters"><Icon name="x" :size="13" /> Clear</button>
          <span class="faint" style="font-size: 12px; margin-left: auto">{{ fmtNumber(total) }} events</span>
        </div>
      </div>
      <div class="table-wrap">
        <table class="data">
          <thead><tr><th>Seen</th><th>Severity</th><th>Category</th><th>Source</th><th>Agent</th><th>Message</th><th></th></tr></thead>
          <tbody>
            <tr v-if="loading"><td colspan="7"><div class="empty"><span class="spinner"></span> Loading log events…</div></td></tr>
            <tr v-else-if="!logs.length"><td colspan="7"><div class="empty"><Icon name="terminal" /> No log events match this view.</div></td></tr>
            <tr v-for="log in logs" :key="log.id">
              <td class="nowrap" :title="new Date(log.ts).toLocaleString()"><span class="mono">{{ fmtDateTime(log.ts) }}</span><div class="cell-sub">{{ relative(log.ts) }}</div></td>
              <td><SeverityBadge :severity="log.severity" /></td>
              <td><span class="badge badge-neutral">{{ log.category }}</span></td>
              <td class="mono faint">{{ log.source }}</td>
              <td><span v-if="log.agent_id" class="inline" style="gap: 7px"><span class="agent-avatar" style="width: 24px; height: 24px; font-size: 9px">{{ initials(log.agent_name || '?') }}</span><span style="font-size: 12px">{{ log.agent_name || 'Unknown' }}</span></span><span v-else class="faint">system</span></td>
              <td><div style="max-width: 620px; font-family: var(--mono); font-size: 11.8px; line-height: 1.5; word-break: break-word">{{ log.message }}</div></td>
              <td><button class="btn btn-icon btn-sm" title="Copy message" @click="copyText(log.message)"><Icon name="copy" :size="13" /></button></td>
            </tr>
          </tbody>
        </table>
      </div>
      <div class="pagination">
        <span>Page {{ page }} of {{ totalPages }} · {{ fmtNumber(total) }} events</span>
        <button class="btn btn-sm" :disabled="page <= 1" @click="go(page - 1)"><Icon name="chevronLeft" :size="14" /></button>
        <button class="btn btn-sm" :disabled="page >= totalPages" @click="go(page + 1)"><Icon name="chevronRight" :size="14" /></button>
      </div>
    </div>
  </div>
</template>
