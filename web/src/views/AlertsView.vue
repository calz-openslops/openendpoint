<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref } from 'vue'
import { RouterLink } from 'vue-router'
import Icon from '../components/Icon.vue'
import Modal from '../components/Modal.vue'
import SeverityBadge from '../components/SeverityBadge.vue'
import StatCard from '../components/StatCard.vue'
import ToolTabs from '../components/ToolTabs.vue'
import { api } from '../api'
import { toast, copyText } from '../toast'
import { onLive } from '../live'
import { canOperate } from '../session'
import { findToolById } from '../tools'
import { relative, fmtNumber, initials } from '../utils'
import type { Agent, Alert } from '../types'

const toolTabs = findToolById('tool5')?.tabs || []
const alerts = ref<Alert[]>([])
const total = ref(0)
const openCounts = ref<Record<string, number>>({})
const agents = ref<Agent[]>([])
const loading = ref(true)
const status = ref('open')
const severity = ref('')
const agentId = ref('')
const page = ref(1)
const pageSize = 25
const showResolve = ref(false)
const resolveTarget = ref<Alert | null>(null)
const resolveNote = ref('')
const resolving = ref(false)
let offLive: (() => void) | undefined
let reloadTimer: number | undefined

const operator = computed(() => canOperate())

const statuses = [
  { key: 'open', label: 'Open' },
  { key: 'acknowledged', label: 'Acknowledged' },
  { key: 'resolved', label: 'Resolved' },
  { key: '', label: 'All' },
]

const totalPages = computed(() => Math.max(1, Math.ceil(total.value / pageSize)))
const openTotal = computed(() => Object.values(openCounts.value).reduce((a, b) => a + b, 0))

async function loadAlerts(quiet = false) {
  if (!quiet) loading.value = true
  try {
    const q = new URLSearchParams({ limit: String(pageSize), offset: String((page.value - 1) * pageSize) })
    if (status.value) q.set('status', status.value)
    if (severity.value) q.set('severity', severity.value)
    if (agentId.value) q.set('agent_id', agentId.value)
    const data = await api<{ alerts: Alert[]; total: number; open_counts: Record<string, number> }>(`/alerts?${q}`)
    alerts.value = data.alerts
    total.value = data.total
    openCounts.value = data.open_counts || {}
  } catch (e: any) {
    if (!quiet) toast(e?.message || 'Failed to load alerts', 'error')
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
  loadAlerts()
}

function setStatus(key: string) {
  status.value = key
  applyFilter()
}

function go(target: number) {
  if (target < 1 || target > totalPages.value) return
  page.value = target
  loadAlerts()
}

async function ack(alert: Alert) {
  try {
    await api(`/alerts/${alert.id}/ack`, { method: 'POST' })
    toast('Alert acknowledged')
    loadAlerts()
  } catch (e: any) {
    toast(e?.message || 'Failed to acknowledge', 'error')
  }
}

function openResolve(alert: Alert) {
  resolveTarget.value = alert
  resolveNote.value = alert.resolution_note || ''
  showResolve.value = true
}

async function confirmResolve() {
  if (!resolveTarget.value) return
  resolving.value = true
  try {
    await api(`/alerts/${resolveTarget.value.id}/resolve`, {
      method: 'POST',
      body: { note: resolveNote.value.trim() },
    })
    toast('Alert resolved')
    showResolve.value = false
    resolveTarget.value = null
    resolveNote.value = ''
    loadAlerts()
  } catch (e: any) {
    toast(e?.message || 'Failed to resolve', 'error')
  } finally {
    resolving.value = false
  }
}

function scheduleReload() {
  clearTimeout(reloadTimer)
  reloadTimer = window.setTimeout(() => loadAlerts(true), 900)
}

onMounted(() => {
  loadAgents()
  loadAlerts()
  offLive = onLive((event) => {
    if (['alert', 'alert_updated'].includes(event.type)) scheduleReload()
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
        <h1 class="page-title">Alerting</h1>
        <p class="page-sub">Unified alert inbox across all tools — triage, acknowledge and resolve events.</p>
      </div>
      <div class="page-actions">
        <button class="btn" @click="loadAlerts(true)"><Icon name="refresh" :size="15" /> Refresh</button>
        <RouterLink to="/tools/alerting/rules" class="btn btn-primary">
          <Icon name="settings" :size="15" /> Manage rules
        </RouterLink>
      </div>
    </div>

    <ToolTabs :tabs="toolTabs" />

    <div class="grid cols-4 mb">
      <StatCard label="Open" :value="fmtNumber(openTotal)" icon="bell" :tone="openTotal ? 'crit' : 'good'" />
      <StatCard label="Security" :value="fmtNumber(openCounts.security || 0)" icon="shield" tone="security" />
      <StatCard label="Critical" :value="fmtNumber(openCounts.critical || 0)" icon="alert" :tone="openCounts.critical ? 'crit' : 'default'" />
      <StatCard label="Warning" :value="fmtNumber(openCounts.warning || 0)" icon="alert" tone="warn" />
    </div>

    <div class="card flush">
      <div class="card-head" style="padding-bottom: 14px">
        <div class="toolbar" style="width: 100%">
          <div class="range-pills">
            <button v-for="s in statuses" :key="s.key" class="range-pill" :class="{ active: status === s.key }" @click="setStatus(s.key)">{{ s.label }}</button>
          </div>
          <select v-model="severity" class="select" style="width: 145px" @change="applyFilter">
            <option value="">All severity</option>
            <option value="security">Security</option>
            <option value="critical">Critical</option>
            <option value="error">Error</option>
            <option value="warning">Warning</option>
            <option value="info">Info</option>
          </select>
          <select v-model="agentId" class="select" style="width: 180px" @change="applyFilter">
            <option value="">All endpoints</option>
            <option v-for="a in agents" :key="a.id" :value="a.id">{{ a.name }}</option>
          </select>
          <span class="faint" style="font-size: 12px; margin-left: auto">{{ fmtNumber(total) }} alerts</span>
        </div>
      </div>

      <div v-if="loading" class="empty"><span class="spinner"></span> Loading alerts…</div>
      <div v-else-if="!alerts.length" class="empty">
        <Icon name="shield" />
        <div style="font-size: 14px; color: var(--text); margin-top: 6px">No alerts in this view</div>
      </div>
      <div v-else class="feed">
        <div v-for="a in alerts" :key="a.id" class="feed-item" style="align-items: flex-start">
          <div class="feed-icon" :class="a.severity"><Icon :name="a.severity === 'security' ? 'shield' : 'alert'" :size="15" /></div>
          <div class="feed-main">
            <div class="between" style="align-items: flex-start; gap: 12px">
              <div style="min-width: 0">
                <div class="feed-title" style="font-size: 13px">{{ a.title }}</div>
                <div class="feed-desc" style="font-size: 12.2px">{{ a.message }}</div>
                <div class="feed-meta">
                  <SeverityBadge :severity="a.severity" />
                  <span class="badge" :class="`badge-${a.status}`">{{ a.status }}</span>
                  <span v-if="a.agent_id" class="inline" style="gap: 5px">
                    <span class="agent-avatar" style="width: 19px; height: 19px; font-size: 8px">{{ initials(a.agent_name || '?') }}</span>
                    {{ a.agent_name || 'Unknown' }}
                  </span>
                  <span v-else>system</span>
                  <span>·</span>
                  <span :title="new Date(a.created_at).toLocaleString()">{{ relative(a.created_at) }}</span>
                </div>
                <div v-if="a.status === 'resolved' && (a.resolution_note || a.resolved_by)" class="auth-note resolve-note">
                  <Icon name="check" :size="13" />
                  <span><strong>Resolved</strong> by {{ a.resolved_by || 'operator' }}<template v-if="a.resolution_note"> — {{ a.resolution_note }}</template></span>
                </div>
              </div>
              <div class="cell-actions" style="flex: 0 0 auto">
                <button v-if="operator && a.status === 'open'" class="btn btn-sm" @click="ack(a)"><Icon name="check" :size="13" /> Ack</button>
                <button v-if="operator && a.status !== 'resolved'" class="btn btn-sm" @click="openResolve(a)">Resolve</button>
                <button class="btn btn-icon btn-sm" title="Copy alert" @click="copyText(`${a.title}: ${a.message}`)"><Icon name="copy" :size="13" /></button>
              </div>
            </div>
          </div>
        </div>
      </div>

      <div class="pagination">
        <span>Page {{ page }} of {{ totalPages }}</span>
        <button class="btn btn-sm" :disabled="page <= 1" @click="go(page - 1)"><Icon name="chevronLeft" :size="14" /></button>
        <button class="btn btn-sm" :disabled="page >= totalPages" @click="go(page + 1)"><Icon name="chevronRight" :size="14" /></button>
      </div>
    </div>

    <Modal :open="showResolve" title="Resolve alert" :subtitle="resolveTarget?.title || ''" width="540px" @close="showResolve = false">
      <div class="form-grid">
        <div class="feed-desc" style="font-size: 12.5px">{{ resolveTarget?.message }}</div>
        <div class="field">
          <label class="label">Resolution note (optional)</label>
          <textarea v-model="resolveNote" class="input" rows="4" maxlength="4000" placeholder="What caused this alert and how was it fixed?"></textarea>
        </div>
      </div>
      <template #footer>
        <button class="btn" @click="showResolve = false">Cancel</button>
        <button class="btn btn-primary" :disabled="resolving" @click="confirmResolve">{{ resolving ? 'Resolving…' : 'Resolve alert' }}</button>
      </template>
    </Modal>
  </div>
</template>
