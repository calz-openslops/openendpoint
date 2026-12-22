<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref } from 'vue'
import Icon from '../components/Icon.vue'
import Modal from '../components/Modal.vue'
import SeverityBadge from '../components/SeverityBadge.vue'
import StatCard from '../components/StatCard.vue'
import { api } from '../api'
import { toast, copyText } from '../toast'
import { onLive } from '../live'
import { canOperate, isAdmin } from '../session'
import { fmtDateTime, relative, fmtNumber, initials } from '../utils'
import type { Agent, Alert, Rule } from '../types'

const tab = ref<'alerts' | 'rules'>('alerts')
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
const showRule = ref(false)
const editing = ref<Rule | null>(null)
const rules = ref<Rule[]>([])
const loadingRules = ref(false)
const savingRule = ref(false)
const showResolve = ref(false)
const resolveTarget = ref<Alert | null>(null)
const resolveNote = ref('')
const resolving = ref(false)
let offLive: (() => void) | undefined
let reloadTimer: number | undefined

const operator = computed(() => canOperate())
const admin = computed(() => isAdmin())

const ruleForm = ref({
  name: '',
  kind: 'cpu',
  operator: 'gt',
  threshold: 90,
  severity: 'warning',
  cooldown_secs: 600,
  enabled: true,
  telegram: true,
  agent_id: '',
})

const ruleKinds = [
  { key: 'cpu', label: 'CPU usage (%)' },
  { key: 'memory', label: 'Memory usage (%)' },
  { key: 'cpu_temp', label: 'CPU temperature (°C)' },
  { key: 'gpu_temp', label: 'GPU temperature (°C)' },
  { key: 'gpu_pct', label: 'GPU usage (%)' },
  { key: 'cpu_power', label: 'CPU power (W)' },
  { key: 'gpu_power', label: 'GPU power (W)' },
  { key: 'system_power', label: 'System power (W)' },
  { key: 'disk', label: 'Disk usage (%)' },
  { key: 'fps_low1', label: '1% low FPS' },
  { key: 'security_log', label: 'Suspicious security log' },
  { key: 'error_log', label: 'Error log event' },
  { key: 'agent_offline', label: 'Agent offline (seconds)' },
]

const statuses = [
  { key: 'open', label: 'Open' },
  { key: 'acknowledged', label: 'Acknowledged' },
  { key: 'resolved', label: 'Resolved' },
  { key: '', label: 'All' },
]

const totalPages = computed(() => Math.max(1, Math.ceil(total.value / pageSize)))
const openTotal = computed(() => Object.values(openCounts.value).reduce((a, b) => a + b, 0))

function kindLabel(kind: string) {
  return ruleKinds.find((k) => k.key === kind)?.label || kind
}

async function loadAlerts() {
  loading.value = true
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
    toast(e?.message || 'Failed to load alerts', 'error')
  } finally {
    loading.value = false
  }
}

async function loadRules() {
  loadingRules.value = true
  try {
    const data = await api<{ rules: Rule[] }>('/rules')
    rules.value = data.rules
  } catch (e: any) {
    toast(e?.message || 'Failed to load rules', 'error')
  } finally {
    loadingRules.value = false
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
    toast('Alert resolved with note')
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

function openNewRule() {
  editing.value = null
  ruleForm.value = { name: '', kind: 'cpu', operator: 'gt', threshold: 90, severity: 'warning', cooldown_secs: 600, enabled: true, telegram: true, agent_id: '' }
  showRule.value = true
}

function openEditRule(rule: Rule) {
  editing.value = rule
  ruleForm.value = {
    name: rule.name,
    kind: rule.kind,
    operator: rule.operator,
    threshold: rule.threshold,
    severity: rule.severity,
    cooldown_secs: rule.cooldown_secs,
    enabled: !!rule.enabled,
    telegram: !!rule.telegram,
    agent_id: rule.agent_id || '',
  }
  showRule.value = true
}

async function saveRule() {
  if (!ruleForm.value.name.trim()) {
    toast('Rule name is required', 'error')
    return
  }
  savingRule.value = true
  const body = {
    ...ruleForm.value,
    agent_id: ruleForm.value.agent_id || null,
  }
  try {
    if (editing.value) {
      await api(`/rules/${editing.value.id}`, { method: 'PATCH', body })
      toast('Rule updated')
    } else {
      await api('/rules', { method: 'POST', body })
      toast('Rule created')
    }
    showRule.value = false
    loadRules()
  } catch (e: any) {
    toast(e?.message || 'Failed to save rule', 'error')
  } finally {
    savingRule.value = false
  }
}

async function toggleRule(rule: Rule, field: 'enabled' | 'telegram') {
  try {
    await api(`/rules/${rule.id}`, { method: 'PATCH', body: { [field]: !rule[field] } })
    loadRules()
  } catch (e: any) {
    toast(e?.message || 'Failed to update rule', 'error')
  }
}

async function deleteRule(rule: Rule) {
  if (!confirm(`Delete rule "${rule.name}"?`)) return
  try {
    await api(`/rules/${rule.id}`, { method: 'DELETE' })
    toast('Rule deleted')
    loadRules()
  } catch (e: any) {
    toast(e?.message || 'Failed to delete rule', 'error')
  }
}

function scheduleReload() {
  clearTimeout(reloadTimer)
  reloadTimer = window.setTimeout(() => {
    loadAlerts()
    if (tab.value === 'rules') loadRules()
  }, 900)
}

onMounted(() => {
  loadAgents()
  loadAlerts()
  loadRules()
  offLive = onLive((event) => {
    if (['alert', 'alert_updated', 'rules_changed'].includes(event.type)) scheduleReload()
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
        <h1 class="page-title">Alerts &amp; rules</h1>
        <p class="page-sub">Threshold breaches, suspicious security events and notification automation.</p>
      </div>
      <div class="page-actions">
        <button class="btn" @click="tab === 'alerts' ? loadAlerts() : loadRules()"><Icon name="refresh" :size="15" /> Refresh</button>
        <button v-if="admin" class="btn btn-primary" @click="openNewRule"><Icon name="plus" :size="15" /> New rule</button>
      </div>
    </div>

    <div class="grid cols-5 mb">
      <StatCard label="Open" :value="fmtNumber(openTotal)" icon="bell" :tone="openTotal ? 'crit' : 'good'" hint="Awaiting triage" />
      <StatCard label="Security" :value="fmtNumber(openCounts.security || 0)" icon="shield" tone="security" hint="Threat-grade events" />
      <StatCard label="Critical" :value="fmtNumber(openCounts.critical || 0)" icon="alert" :tone="openCounts.critical ? 'crit' : 'default'" hint="Immediate attention" />
      <StatCard label="Warning" :value="fmtNumber(openCounts.warning || 0)" icon="alert" tone="warn" hint="Threshold breaches" />
      <StatCard label="Rules" :value="fmtNumber(rules.filter((r) => r.enabled).length)" icon="settings" :hint="`${rules.length} configured`" />
    </div>

    <div class="tabs">
      <button class="tab" :class="{ active: tab === 'alerts' }" @click="tab = 'alerts'">Alert inbox <span class="faint">({{ fmtNumber(total) }})</span></button>
      <button class="tab" :class="{ active: tab === 'rules' }" @click="tab = 'rules'">Detection rules <span class="faint">({{ rules.length }})</span></button>
    </div>

    <template v-if="tab === 'alerts'">
      <div class="card flush">
        <div class="card-head" style="padding-bottom: 14px">
          <div class="toolbar" style="width: 100%">
            <div class="range-pills">
              <button v-for="s in statuses" :key="s.key" class="range-pill" :class="{ active: status === s.key }" @click="setStatus(s.key)">{{ s.label }}</button>
            </div>
            <select v-model="severity" class="select" style="width: 145px" @change="applyFilter"><option value="">All severity</option><option value="security">Security</option><option value="critical">Critical</option><option value="error">Error</option><option value="warning">Warning</option><option value="info">Info</option></select>
            <select v-model="agentId" class="select" style="width: 180px" @change="applyFilter"><option value="">All agents</option><option v-for="a in agents" :key="a.id" :value="a.id">{{ a.name }}</option></select>
            <span class="faint" style="font-size: 12px; margin-left: auto">{{ fmtNumber(total) }} alerts</span>
          </div>
        </div>

        <div v-if="loading" class="empty"><span class="spinner"></span> Loading alerts…</div>
        <div v-else-if="!alerts.length" class="empty"><Icon name="shield" /><div style="font-size: 14px; color: var(--ice); margin-top: 6px">No alerts in this view</div><div class="faint" style="margin-top: 4px">All quiet on the wire.</div></div>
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
                    <span v-if="a.agent_id" class="inline" style="gap: 5px"><span class="agent-avatar" style="width: 19px; height: 19px; font-size: 8px">{{ initials(a.agent_name || '?') }}</span>{{ a.agent_name || 'Unknown' }}</span>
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
    </template>

    <template v-else>
      <div class="card flush">
        <div class="card-head" style="padding-bottom: 12px">
          <div><h3 class="card-title">Detection rules</h3><p class="card-sub">Rules are evaluated server-side on every ingest. Cooldowns prevent alert storms.</p></div>
          <div class="card-actions"><button v-if="admin" class="btn btn-sm btn-primary" @click="openNewRule"><Icon name="plus" :size="14" /> New rule</button></div>
        </div>
        <div class="table-wrap">
          <table class="data">
            <thead><tr><th>Rule</th><th>Condition</th><th>Severity</th><th>Scope</th><th>Cooldown</th><th>Telegram</th><th>Enabled</th><th></th></tr></thead>
            <tbody>
              <tr v-if="loadingRules"><td colspan="8"><div class="empty"><span class="spinner"></span> Loading rules…</div></td></tr>
              <tr v-for="r in rules" :key="r.id">
                <td><div class="cell-main">{{ r.name }}</div><div class="cell-sub">{{ kindLabel(r.kind) }}</div></td>
                <td class="mono">{{ r.operator === 'gt' ? '>' : r.operator === 'gte' ? '≥' : r.operator === 'lt' ? '<' : '≤' }} {{ r.threshold }}</td>
                <td><SeverityBadge :severity="r.severity" /></td>
                <td><span class="badge badge-neutral">{{ r.agent_id ? (agents.find((a) => a.id === r.agent_id)?.name || 'agent') : 'fleet' }}</span></td>
                <td class="mono faint">{{ r.cooldown_secs }}s</td>
                <td><button class="chip" :class="{ active: r.telegram }" :disabled="!admin" @click="admin && toggleRule(r, 'telegram')"><span class="dot"></span>{{ r.telegram ? 'on' : 'off' }}</button></td>
                <td><button class="chip" :class="{ active: r.enabled }" :disabled="!admin" @click="admin && toggleRule(r, 'enabled')"><span class="dot"></span>{{ r.enabled ? 'enabled' : 'paused' }}</button></td>
                <td><div v-if="admin" class="cell-actions"><button class="btn btn-icon btn-sm" title="Edit" @click="openEditRule(r)"><Icon name="edit" :size="13" /></button><button class="btn btn-icon btn-sm btn-danger" title="Delete" @click="deleteRule(r)"><Icon name="trash" :size="13" /></button></div></td>
              </tr>
            </tbody>
          </table>
        </div>
      </div>
    </template>

    <Modal :open="showRule" :title="editing ? 'Edit detection rule' : 'Create detection rule'" subtitle="Numeric rules apply to live metrics; log rules fire on matching security or error events." width="620px" @close="showRule = false">
      <div class="form-grid">
        <div class="field"><label class="label">Rule name</label><input v-model="ruleForm.name" class="input" placeholder="High CPU usage" /></div>
        <div class="form-row">
          <div class="field"><label class="label">Metric</label><select v-model="ruleForm.kind" class="select"><option v-for="k in ruleKinds" :key="k.key" :value="k.key">{{ k.label }}</option></select></div>
          <div class="field"><label class="label">Severity</label><select v-model="ruleForm.severity" class="select"><option value="info">Info</option><option value="warning">Warning</option><option value="error">Error</option><option value="critical">Critical</option><option value="security">Security</option></select></div>
        </div>
        <div class="form-row-3">
          <div class="field"><label class="label">Operator</label><select v-model="ruleForm.operator" class="select"><option value="gt">greater than</option><option value="gte">greater or equal</option><option value="lt">less than</option><option value="lte">less or equal</option></select></div>
          <div class="field"><label class="label">Threshold</label><input v-model.number="ruleForm.threshold" class="input" type="number" step="any" /></div>
          <div class="field"><label class="label">Cooldown (s)</label><input v-model.number="ruleForm.cooldown_secs" class="input" type="number" min="10" max="86400" /></div>
        </div>
        <div class="field"><label class="label">Scope</label><select v-model="ruleForm.agent_id" class="select"><option value="">All agents (fleet-wide)</option><option v-for="a in agents" :key="a.id" :value="a.id">{{ a.name }} · {{ a.hostname }}</option></select></div>
        <div class="inline wrap" style="gap: 18px">
          <label class="check"><input v-model="ruleForm.enabled" type="checkbox" /> Enabled</label>
          <label class="check"><input v-model="ruleForm.telegram" type="checkbox" /> Send Telegram notification</label>
        </div>
        <p class="auth-note" style="margin: 0">For log rules the threshold is ignored; for agent-offline rules the threshold is the silence window in seconds.</p>
      </div>
      <template #footer><button class="btn" @click="showRule = false">Cancel</button><button class="btn btn-primary" :disabled="savingRule" @click="saveRule">{{ savingRule ? 'Saving…' : editing ? 'Save rule' : 'Create rule' }}</button></template>
    </Modal>

    <Modal :open="showResolve" title="Resolve alert" :subtitle="resolveTarget?.title || ''" width="560px" @close="showResolve = false">
      <div class="form-grid">
        <div class="feed-desc" style="font-size: 12.5px">{{ resolveTarget?.message }}</div>
        <div class="field">
          <label class="label">Resolution note</label>
          <textarea
            v-model="resolveNote"
            class="input"
            rows="5"
            maxlength="4000"
            placeholder="What caused this alert and what did you change? This is stored with the alert for future reference."
          ></textarea>
          <div class="faint" style="font-size: 11px">Optional, but recommended. {{ resolveNote.length }}/4000</div>
        </div>
      </div>
      <template #footer>
        <button class="btn" @click="showResolve = false">Cancel</button>
        <button class="btn btn-primary" :disabled="resolving" @click="confirmResolve">{{ resolving ? 'Resolving…' : 'Resolve alert' }}</button>
      </template>
    </Modal>
  </div>
</template>
