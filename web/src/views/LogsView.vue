<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, reactive, ref, watch } from 'vue'
import { RouterLink, useRoute, useRouter } from 'vue-router'
import Icon from '../components/Icon.vue'
import Modal from '../components/Modal.vue'
import SeverityBadge from '../components/SeverityBadge.vue'
import ToolTabs from '../components/ToolTabs.vue'
import { api } from '../api'
import { toast, copyText } from '../toast'
import { onLive } from '../live'
import { canOperate } from '../session'
import { findToolById } from '../tools'
import { fmtDateTime, relative, fmtNumber, initials } from '../utils'
import type { Agent, LogEntry } from '../types'

const route = useRoute()
const router = useRouter()
const toolTabs = findToolById('tool2')?.tabs || []
const operator = computed(() => canOperate())

const logs = ref<LogEntry[]>([])
const agents = ref<Agent[]>([])
const total = ref(0)
const page = ref(1)
const pageSize = 50
const loading = ref(true)
const search = ref('')
const severity = ref('')
const threatLevel = ref('')
const category = ref('')
const agentId = ref(typeof route.query.agent_id === 'string' ? route.query.agent_id : '')
const rangeHours = ref(168)
const counts = ref<Record<string, number>>({})
const threatCounts = ref<Record<string, number>>({})
let offLive: (() => void) | undefined
let searchTimer: number | undefined

// 1-click Ignore / Mute modal state
const showMute = ref(false)
const savingMute = ref(false)
const muteTarget = ref<LogEntry | null>(null)
const muteForm = reactive({
  scope: 'machine' as 'machine' | 'all',
  name: '',
  event_id: '',
  match_source: '',
  match_text: '',
  reason: '',
})

const categories = ['', 'auth', 'system', 'application', 'security', 'defender', 'audit']
const severities = ['', 'security', 'critical', 'error', 'warning', 'info']

const totalPages = computed(() => Math.max(1, Math.ceil(total.value / pageSize)))
const rangeFrom = computed(() => (rangeHours.value > 0 ? Date.now() - rangeHours.value * 3_600_000 : undefined))
const totalInRange = computed(() => Object.values(counts.value).reduce((a, b) => a + b, 0))

async function load(quiet = false) {
  if (!quiet) loading.value = true
  try {
    const q = new URLSearchParams({ page: String(page.value), page_size: String(pageSize) })
    if (severity.value) q.set('severity', severity.value)
    if (threatLevel.value) q.set('threat_level', threatLevel.value)
    if (category.value) q.set('category', category.value)
    if (agentId.value) q.set('agent_id', agentId.value)
    if (search.value.trim()) q.set('q', search.value.trim())
    if (rangeFrom.value) q.set('from', String(rangeFrom.value))
    const data = await api<{
      logs: LogEntry[]
      total: number
      counts: Record<string, number>
      threat_counts?: Record<string, number>
    }>(`/logs?${q}`)
    logs.value = data.logs
    total.value = data.total
    counts.value = data.counts || {}
    threatCounts.value = data.threat_counts || {}
  } catch (e: any) {
    if (!quiet) toast(e?.message || 'Failed to load logs', 'error')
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

function setThreat(level: string) {
  threatLevel.value = threatLevel.value === level ? '' : level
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
  threatLevel.value = ''
  category.value = ''
  agentId.value = ''
  rangeHours.value = 168
  page.value = 1
  if (route.query.agent_id) router.replace('/tools/logs')
  load()
}

function openMuteModal(log: LogEntry) {
  muteTarget.value = log
  muteForm.scope = log.agent_id ? 'machine' : 'all'
  const label = log.template_title || (log.event_id ? `Event ${log.event_id}` : log.source)
  muteForm.name = `Ignore ${label}`
  muteForm.event_id = log.event_id || ''
  muteForm.match_source = log.event_id ? '' : log.source
  muteForm.match_text = log.event_id ? '' : log.message.slice(0, 80)
  muteForm.reason = ''
  showMute.value = true
}

async function saveMuteRule() {
  if (!muteForm.name.trim()) {
    toast('Rule name is required', 'error')
    return
  }
  savingMute.value = true
  try {
    await api('/logs/ignores', {
      method: 'POST',
      body: {
        name: muteForm.name.trim(),
        agent_id: muteForm.scope === 'machine' ? muteTarget.value?.agent_id || null : null,
        template_id: muteTarget.value?.template_id || null,
        event_id: muteForm.event_id.trim(),
        match_source: muteForm.match_source.trim(),
        match_text: muteForm.match_text.trim(),
        reason: muteForm.reason.trim(),
      },
    })
    showMute.value = false
    toast(
      muteForm.scope === 'machine'
        ? `Future alerts muted on ${muteTarget.value?.agent_name || 'this machine'}`
        : 'Future alerts muted on all machines',
    )
  } catch (e: any) {
    toast(e?.message || 'Failed to create ignore rule', 'error')
  } finally {
    savingMute.value = false
  }
}

function threatLabel(lvl: string | null | undefined) {
  if (lvl === 'emergency') return 'Emergency'
  if (lvl === 'high') return 'High'
  if (lvl === 'low') return 'Low'
  return ''
}

watch(search, () => {
  clearTimeout(searchTimer)
  searchTimer = window.setTimeout(applyFilter, 350)
})
watch([severity, category, agentId], applyFilter)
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
  searchTimer = window.setTimeout(() => load(true), 1500)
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
</script>

<template>
  <div>
    <div class="page-head">
      <div>
        <h1 class="page-title">Logs</h1>
        <p class="page-sub">Endpoint security and system logs with plain-English explanations, threat levels, and spam protection.</p>
      </div>
      <div class="page-actions">
        <div class="range-pills">
          <button v-for="r in [{ h: 24, l: '24H' }, { h: 168, l: '7D' }, { h: 720, l: '30D' }, { h: 0, l: 'All' }]" :key="r.h" class="range-pill" :class="{ active: rangeHours === r.h }" @click="setRange(r.h)">{{ r.l }}</button>
        </div>
        <button class="btn" @click="load(true)"><Icon name="refresh" :size="15" /> Refresh</button>
      </div>
    </div>

    <ToolTabs :tabs="toolTabs" />

    <!-- Threat Level Filter Cards -->
    <div class="grid cols-4 mb">
      <div class="card stat pointer" :style="threatLevel === 'emergency' ? { borderColor: 'var(--crit)' } : {}" @click="setThreat('emergency')">
        <div class="stat-top"><span class="badge badge-emergency">Emergency</span><span>Immediate action</span></div>
        <div class="stat-value">{{ fmtNumber(threatCounts.emergency || 0) }}</div>
        <div class="stat-hint">Critical tampering or malware</div>
      </div>
      <div class="card stat pointer" :style="threatLevel === 'high' ? { borderColor: 'var(--warn)' } : {}" @click="setThreat('high')">
        <div class="stat-top"><span class="badge badge-high">High</span><span>Security review</span></div>
        <div class="stat-value">{{ fmtNumber(threatCounts.high || 0) }}</div>
        <div class="stat-hint">Failed auth, crashes, persistence</div>
      </div>
      <div class="card stat pointer" :style="threatLevel === 'low' ? { borderColor: 'var(--good)' } : {}" @click="setThreat('low')">
        <div class="stat-top"><span class="badge badge-low">Low</span><span>Routine / audit</span></div>
        <div class="stat-value">{{ fmtNumber(threatCounts.low || 0) }}</div>
        <div class="stat-hint">Muted from Telegram by default</div>
      </div>
      <div class="card stat pointer" :style="threatLevel === '' ? { borderColor: 'var(--primary-ink)' } : {}" @click="threatLevel = ''; applyFilter()">
        <div class="stat-top"><span class="badge badge-neutral">All Logs</span><span>Selected range</span></div>
        <div class="stat-value">{{ fmtNumber(totalInRange) }}</div>
        <div class="stat-hint">Click any threat level to filter</div>
      </div>
    </div>

    <div class="card flush">
      <div class="card-head" style="padding-bottom: 14px">
        <div class="toolbar" style="width: 100%">
          <div class="search-box">
            <Icon name="search" />
            <input v-model="search" class="input" placeholder="Search Event ID (e.g. 4625), message, source, or template…" />
          </div>
          <select v-model="severity" class="select" style="width: 140px">
            <option value="">All severities</option>
            <option v-for="s in severities.slice(1)" :key="s" :value="s">{{ s }}</option>
          </select>
          <select v-model="category" class="select" style="width: 145px">
            <option value="">All categories</option>
            <option v-for="c in categories.slice(1)" :key="c" :value="c">{{ c }}</option>
          </select>
          <select v-model="agentId" class="select" style="width: 170px">
            <option value="">All computers</option>
            <option v-for="a in agents" :key="a.id" :value="a.id">{{ a.name }}</option>
          </select>
          <button v-if="severity || threatLevel || category || agentId || search" class="btn btn-sm" @click="clearFilters">
            <Icon name="x" :size="13" /> Clear
          </button>
          <span class="faint" style="font-size: 12px; margin-left: auto">{{ fmtNumber(total) }} events</span>
        </div>
      </div>

      <div class="table-wrap">
        <table class="data">
          <thead>
            <tr>
              <th>Seen</th>
              <th>Threat &amp; Severity</th>
              <th>Endpoint</th>
              <th>Event Explanation &amp; Raw Log</th>
              <th class="right">Actions</th>
            </tr>
          </thead>
          <tbody>
            <tr v-if="loading">
              <td colspan="5"><div class="empty"><span class="spinner"></span> Loading log events…</div></td>
            </tr>
            <tr v-else-if="!logs.length">
              <td colspan="5">
                <div class="empty">
                  <Icon name="terminal" />
                  <div style="font-weight: 600; color: var(--text)">No log events recorded yet</div>
                  <p style="max-width: 480px; margin: 6px auto 14px">
                    Built-in Windows Security &amp; Critical log templates are already configured and ready. When agents report logs, matching events automatically attach plain-English explanations and threat levels.
                  </p>
                  <div class="inline" style="justify-content: center; gap: 8px">
                    <RouterLink to="/tools/logs/templates" class="btn btn-primary btn-sm">Review Log Templates →</RouterLink>
                    <RouterLink to="/tools/logs/ignores" class="btn btn-sm">Configure Ignore Rules</RouterLink>
                  </div>
                </div>
              </td>
            </tr>
            <tr v-for="log in logs" :key="log.id">
              <td class="nowrap" :title="new Date(log.ts).toLocaleString()">
                <span class="mono">{{ fmtDateTime(log.ts) }}</span>
                <div class="cell-sub">{{ relative(log.ts) }}</div>
              </td>

              <td class="nowrap">
                <div class="inline wrap" style="gap: 5px">
                  <span v-if="log.threat_level" class="badge" :class="`badge-${log.threat_level}`">{{ threatLabel(log.threat_level) }}</span>
                  <SeverityBadge :severity="log.severity" />
                </div>
                <div class="inline wrap mt-sm" style="gap: 5px">
                  <span v-if="log.event_id" class="badge badge-neutral mono">ID {{ log.event_id }}</span>
                  <span v-if="log.alert_suppressed" class="badge badge-neutral" title="Alert suppressed by an ignore rule">Muted</span>
                </div>
              </td>

              <td class="nowrap">
                <span v-if="log.agent_id" class="inline" style="gap: 7px">
                  <span class="agent-avatar" style="width: 24px; height: 24px; font-size: 9px">{{ initials(log.agent_name || '?') }}</span>
                  <div>
                    <div style="font-size: 12.5px; font-weight: 600">{{ log.agent_name || 'Unknown' }}</div>
                    <div class="cell-sub mono">{{ log.source }}</div>
                  </div>
                </span>
                <div v-else>
                  <span class="faint">system</span>
                  <div class="cell-sub mono">{{ log.source }}</div>
                </div>
              </td>

              <td style="min-width: 340px; max-width: 640px">
                <div
                  v-if="log.template_title"
                  class="log-explain-box"
                  :class="log.threat_level ? `threat-${log.threat_level}` : ''"
                >
                  <div class="log-explain-title">{{ log.template_title }}</div>
                  <div v-if="log.template_explanation" class="log-explain-text">{{ log.template_explanation }}</div>
                  <div v-if="log.template_action" class="log-explain-action">Action: {{ log.template_action }}</div>
                </div>
                <div style="font-family: var(--mono); font-size: 11.6px; line-height: 1.5; word-break: break-word; color: var(--muted)">
                  {{ log.message }}
                </div>
              </td>

              <td class="right nowrap">
                <div class="cell-actions">
                  <button v-if="operator" class="btn btn-sm" title="Ignore future alerts for this log" @click="openMuteModal(log)">
                    Ignore
                  </button>
                  <button class="btn btn-icon btn-sm" title="Copy raw message" @click="copyText(log.message)">
                    <Icon name="copy" :size="13" />
                  </button>
                </div>
              </td>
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

    <!-- 1-click Ignore / Mute Alert Modal -->
    <Modal
      :open="showMute"
      title="Ignore this log from alerting"
      subtitle="Matching logs will still be recorded in Tool 2, but will not trigger alerts or Telegram notifications."
      width="520px"
      @close="showMute = false"
    >
      <div class="form-grid">
        <div class="field">
          <label class="label">Apply to</label>
          <div class="range-pills">
            <button
              v-if="muteTarget?.agent_id"
              type="button"
              class="range-pill"
              :class="{ active: muteForm.scope === 'machine' }"
              @click="muteForm.scope = 'machine'"
            >
              Only {{ muteTarget.agent_name || 'this computer' }}
            </button>
            <button
              type="button"
              class="range-pill"
              :class="{ active: muteForm.scope === 'all' }"
              @click="muteForm.scope = 'all'"
            >
              All computers
            </button>
          </div>
        </div>
        <div class="field">
          <label class="label">Rule name</label>
          <input v-model="muteForm.name" class="input" placeholder="e.g. Mute noisy service login on DC-01" />
        </div>
        <div class="form-row">
          <div class="field">
            <label class="label">Event ID (optional)</label>
            <input v-model="muteForm.event_id" class="input mono" placeholder="e.g. 4625" />
          </div>
          <div class="field">
            <label class="label">Source contains (optional)</label>
            <input v-model="muteForm.match_source" class="input mono" placeholder="e.g. Security" />
          </div>
        </div>
        <div class="field">
          <label class="label">Message contains (optional)</label>
          <input v-model="muteForm.match_text" class="input mono" placeholder="Keyword or phrase to ignore" />
        </div>
        <div class="field">
          <label class="label">Reason (optional)</label>
          <input v-model="muteForm.reason" class="input" placeholder="Why this event is safe to mute" />
        </div>
      </div>
      <template #footer>
        <button class="btn" @click="showMute = false">Cancel</button>
        <button class="btn btn-primary" :disabled="savingMute" @click="saveMuteRule">
          {{ savingMute ? 'Saving…' : 'Save Ignore Rule' }}
        </button>
      </template>
    </Modal>
  </div>
</template>
