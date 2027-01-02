<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref } from 'vue'
import Icon from '../components/Icon.vue'
import Modal from '../components/Modal.vue'
import SeverityBadge from '../components/SeverityBadge.vue'
import ToolTabs from '../components/ToolTabs.vue'
import { api } from '../api'
import { toast } from '../toast'
import { confirmDialog } from '../confirm'
import { onLive } from '../live'
import { isAdmin } from '../session'
import { findToolById } from '../tools'
import type { Agent, Rule } from '../types'

interface RuleKindDef {
  key: string
  label: string
  group: 'hardware' | 'logs' | 'inventory' | 'remote' | 'fleet'
}

const ruleKinds: RuleKindDef[] = [
  { key: 'cpu', label: 'CPU usage (%)', group: 'hardware' },
  { key: 'memory', label: 'Memory usage (%)', group: 'hardware' },
  { key: 'cpu_temp', label: 'CPU temperature (°C)', group: 'hardware' },
  { key: 'gpu_temp', label: 'GPU temperature (°C)', group: 'hardware' },
  { key: 'gpu_pct', label: 'GPU usage (%)', group: 'hardware' },
  { key: 'cpu_power', label: 'CPU power (W)', group: 'hardware' },
  { key: 'gpu_power', label: 'GPU power (W)', group: 'hardware' },
  { key: 'system_power', label: 'System power (W)', group: 'hardware' },
  { key: 'disk', label: 'Disk usage (%)', group: 'hardware' },
  { key: 'fps_low1', label: '1% low FPS', group: 'hardware' },
  { key: 'security_log', label: 'Suspicious security log', group: 'logs' },
  { key: 'error_log', label: 'Error log event', group: 'logs' },
  { key: 'inventory_change', label: 'Hardware inventory changed', group: 'inventory' },
  { key: 'software_change', label: 'Installed software changed', group: 'inventory' },
  { key: 'remote_access', label: 'Remote session started', group: 'remote' },
  { key: 'deployment_failed', label: 'Software deployment failed', group: 'remote' },
  { key: 'agent_offline', label: 'Endpoint offline (seconds)', group: 'fleet' },
]

const groupMeta: Array<{ key: RuleKindDef['group']; title: string; subtitle: string }> = [
  { key: 'hardware', title: 'Tool 1 · Hardware & Energy', subtitle: 'CPU, memory, temperatures, power draw and disk' },
  { key: 'logs', title: 'Tool 2 · Logs & Security', subtitle: 'Suspicious authentication, system and error logs' },
  { key: 'inventory', title: 'Tool 3 · Computer Inventory', subtitle: 'Asset hardware and software change alerts' },
  { key: 'remote', title: 'Tool 4 · Remote & Software', subtitle: 'Remote access sessions and software deployment failures' },
  { key: 'fleet', title: 'Fleet Health', subtitle: 'Endpoint connectivity and heartbeat checks' },
]

const toolTabs = findToolById('tool5')?.tabs || []
const admin = computed(() => isAdmin())
const rules = ref<Rule[]>([])
const agents = ref<Agent[]>([])
const loading = ref(true)
const alertingEnabled = ref(true)
const savingMaster = ref(false)

const showRule = ref(false)
const editing = ref<Rule | null>(null)
const savingRule = ref(false)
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
let offLive: (() => void) | undefined

function kindDef(kind: string) {
  return ruleKinds.find((k) => k.key === kind)
}

function kindLabel(kind: string) {
  return kindDef(kind)?.label || kind
}

function groupOf(kind: string): RuleKindDef['group'] {
  return kindDef(kind)?.group || 'fleet'
}

const grouped = computed(() =>
  groupMeta.map((g) => {
    const items = rules.value.filter((r) => groupOf(r.kind) === g.key)
    const enabledCount = items.filter((r) => r.enabled).length
    return { ...g, items, enabledCount }
  }),
)

const totalEnabled = computed(() => rules.value.filter((r) => r.enabled).length)

async function load() {
  loading.value = true
  try {
    const reqs: Promise<any>[] = [
      api<{ rules: Rule[] }>('/rules'),
      api<{ agents: Agent[] }>('/agents'),
    ]
    if (admin.value) reqs.push(api<Record<string, any>>('/settings'))
    const [rData, aData, sData] = await Promise.all(reqs)
    rules.value = rData.rules
    agents.value = aData.agents
    if (sData && sData.alerting_enabled !== undefined) {
      alertingEnabled.value = String(sData.alerting_enabled) !== 'false'
    }
  } catch (e: any) {
    toast(e?.message || 'Failed to load alert rules', 'error')
  } finally {
    loading.value = false
  }
}

async function toggleMaster() {
  if (!admin.value) return
  savingMaster.value = true
  const next = !alertingEnabled.value
  try {
    await api('/settings', { method: 'PATCH', body: { alerting_enabled: String(next) } })
    alertingEnabled.value = next
    toast(next ? 'Global alerting enabled' : 'All alerting paused')
  } catch (e: any) {
    toast(e?.message || 'Failed to update master switch', 'error')
  } finally {
    savingMaster.value = false
  }
}

async function toggleRule(rule: Rule, field: 'enabled' | 'telegram') {
  if (!admin.value) return
  try {
    await api(`/rules/${rule.id}`, { method: 'PATCH', body: { [field]: !rule[field] } })
    rule[field] = !rule[field]
  } catch (e: any) {
    toast(e?.message || 'Failed to update rule', 'error')
  }
}

async function toggleGroup(items: Rule[], enable: boolean) {
  if (!admin.value || !items.length) return
  try {
    await api('/rules/bulk', {
      method: 'POST',
      body: { ids: items.map((r) => r.id), enabled: enable },
    })
    toast(enable ? 'Group alerts enabled' : 'Group alerts disabled')
    load()
  } catch (e: any) {
    toast(e?.message || 'Bulk update failed', 'error')
  }
}

function openNewRule(defaultKind = 'cpu') {
  editing.value = null
  ruleForm.value = {
    name: '',
    kind: defaultKind,
    operator: 'gt',
    threshold: 90,
    severity: 'warning',
    cooldown_secs: 600,
    enabled: true,
    telegram: true,
    agent_id: '',
  }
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
  const body = { ...ruleForm.value, agent_id: ruleForm.value.agent_id || null }
  try {
    if (editing.value) {
      await api(`/rules/${editing.value.id}`, { method: 'PATCH', body })
      toast('Rule updated')
    } else {
      await api('/rules', { method: 'POST', body })
      toast('Rule created')
    }
    showRule.value = false
    load()
  } catch (e: any) {
    toast(e?.message || 'Failed to save rule', 'error')
  } finally {
    savingRule.value = false
  }
}

async function deleteRule(rule: Rule) {
  const ok = await confirmDialog({
    title: 'Delete Alert Rule',
    message: `Delete alert rule "${rule.name}"?`,
    confirmText: 'Delete Rule',
    tone: 'danger',
  })
  if (!ok) return
  try {
    await api(`/rules/${rule.id}`, { method: 'DELETE' })
    toast('Rule deleted')
    load()
  } catch (e: any) {
    toast(e?.message || 'Delete failed', 'error')
  }
}

onMounted(() => {
  load()
  offLive = onLive((event) => {
    if (['rules_changed', 'settings_changed'].includes(event.type)) load()
  })
})
onBeforeUnmount(() => offLive?.())
</script>

<template>
  <div>
    <div class="page-head">
      <div>
        <h1 class="page-title">Alert Rules &amp; Controls</h1>
        <p class="page-sub">Turn any alert on or off per rule, per tool group, or globally across the platform.</p>
      </div>
      <div class="page-actions">
        <button class="btn" @click="load"><Icon name="refresh" :size="15" /> Refresh</button>
        <button v-if="admin" class="btn btn-primary" @click="openNewRule()"><Icon name="plus" :size="15" /> New rule</button>
      </div>
    </div>

    <ToolTabs :tabs="toolTabs" />

    <!-- Master Switch -->
    <div class="card mb">
      <div class="card-body between wrap">
        <div class="inline" style="gap: 12px">
          <div class="stat-icon" :style="!alertingEnabled ? { background: 'var(--crit-soft)', color: 'var(--crit)' } : {}">
            <Icon name="bell" :size="16" />
          </div>
          <div>
            <div style="font-weight: 700; font-size: 14px">
              Global Alerting ·
              <span :style="{ color: alertingEnabled ? 'var(--accent-ink)' : 'var(--crit)' }">
                {{ alertingEnabled ? 'Active' : 'Paused' }}
              </span>
            </div>
            <div class="faint" style="font-size: 12px">
              {{ totalEnabled }} of {{ rules.length }} rules enabled. Pause globally during maintenance without losing rule settings.
            </div>
          </div>
        </div>
        <div class="inline">
          <span class="faint" style="font-size: 12px">{{ alertingEnabled ? 'Enabled' : 'Disabled' }}</span>
          <button
            class="switch"
            :class="{ on: alertingEnabled }"
            :disabled="!admin || savingMaster"
            :aria-label="alertingEnabled ? 'Pause all alerting' : 'Enable global alerting'"
            @click="toggleMaster"
          ></button>
        </div>
      </div>
    </div>

    <div v-if="loading" class="loading-page"><span class="spinner" style="width: 24px; height: 24px"></span> Loading rules…</div>

    <template v-else>
      <div v-for="group in grouped" :key="group.key" class="card flush mb">
        <div class="card-head" style="padding-bottom: 12px">
          <div>
            <h3 class="card-title">{{ group.title }}</h3>
            <p class="card-sub">{{ group.subtitle }} · {{ group.enabledCount }}/{{ group.items.length }} active</p>
          </div>
          <div v-if="admin" class="card-actions">
            <template v-if="group.items.length">
              <button
                v-if="group.enabledCount < group.items.length"
                class="btn btn-sm"
                @click="toggleGroup(group.items, true)"
              >Enable all</button>
              <button
                v-if="group.enabledCount > 0"
                class="btn btn-sm"
                @click="toggleGroup(group.items, false)"
              >Disable all</button>
            </template>
            <button
              v-else
              class="btn btn-sm"
              @click="openNewRule(ruleKinds.find((k) => k.group === group.key)?.key || 'cpu')"
            >
              <Icon name="plus" :size="13" /> Add rule
            </button>
          </div>
        </div>

        <div v-if="!group.items.length" class="empty" style="padding: 20px">
          No rules configured for {{ group.title }} yet.
        </div>

        <div v-else class="table-wrap">
          <table class="data">
            <thead>
              <tr>
                <th>Rule</th>
                <th>Condition</th>
                <th>Severity</th>
                <th>Scope</th>
                <th>Cooldown</th>
                <th>Alert</th>
                <th>Notify</th>
                <th></th>
              </tr>
            </thead>
            <tbody>
              <tr v-for="r in group.items" :key="r.id" :style="!r.enabled ? { opacity: 0.6 } : {}">
                <td>
                  <div class="cell-main">{{ r.name }}</div>
                  <div class="cell-sub">{{ kindLabel(r.kind) }}</div>
                </td>
                <td class="mono">{{ r.operator === 'gt' ? '>' : r.operator === 'gte' ? '≥' : r.operator === 'lt' ? '<' : '≤' }} {{ r.threshold }}</td>
                <td><SeverityBadge :severity="r.severity" /></td>
                <td><span class="badge badge-neutral">{{ r.agent_id ? (agents.find((a) => a.id === r.agent_id)?.name || 'endpoint') : 'all' }}</span></td>
                <td class="mono faint">{{ r.cooldown_secs }}s</td>
                <td>
                  <button
                    class="switch"
                    :class="{ on: r.enabled }"
                    :disabled="!admin"
                    :title="r.enabled ? 'Disable this alert' : 'Enable this alert'"
                    @click="toggleRule(r, 'enabled')"
                  ></button>
                </td>
                <td>
                  <button
                    class="switch"
                    :class="{ on: r.telegram }"
                    :disabled="!admin"
                    :title="r.telegram ? 'Mute external notification' : 'Send external notification'"
                    @click="toggleRule(r, 'telegram')"
                  ></button>
                </td>
                <td>
                  <div v-if="admin" class="cell-actions">
                    <button class="btn btn-icon btn-sm" title="Edit" @click="openEditRule(r)"><Icon name="edit" :size="13" /></button>
                    <button class="btn btn-icon btn-sm btn-danger" title="Delete" @click="deleteRule(r)"><Icon name="trash" :size="13" /></button>
                  </div>
                </td>
              </tr>
            </tbody>
          </table>
        </div>
      </div>
    </template>

    <Modal :open="showRule" :title="editing ? 'Edit alert rule' : 'Create alert rule'" subtitle="Configure when an alert fires and whether it sends notifications." width="600px" @close="showRule = false">
      <div class="form-grid">
        <div class="field"><label class="label">Rule name</label><input v-model="ruleForm.name" class="input" placeholder="High CPU usage" /></div>
        <div class="form-row">
          <div class="field">
            <label class="label">Source / metric</label>
            <select v-model="ruleForm.kind" class="select">
              <option v-for="k in ruleKinds" :key="k.key" :value="k.key">{{ k.label }}</option>
            </select>
          </div>
          <div class="field">
            <label class="label">Severity</label>
            <select v-model="ruleForm.severity" class="select">
              <option value="info">Info</option>
              <option value="warning">Warning</option>
              <option value="error">Error</option>
              <option value="critical">Critical</option>
              <option value="security">Security</option>
            </select>
          </div>
        </div>
        <div class="form-row-3">
          <div class="field">
            <label class="label">Operator</label>
            <select v-model="ruleForm.operator" class="select">
              <option value="gt">greater than</option>
              <option value="gte">greater or equal</option>
              <option value="lt">less than</option>
              <option value="lte">less or equal</option>
            </select>
          </div>
          <div class="field"><label class="label">Threshold</label><input v-model.number="ruleForm.threshold" class="input" type="number" step="any" /></div>
          <div class="field"><label class="label">Cooldown (s)</label><input v-model.number="ruleForm.cooldown_secs" class="input" type="number" min="10" max="86400" /></div>
        </div>
        <div class="field">
          <label class="label">Scope</label>
          <select v-model="ruleForm.agent_id" class="select">
            <option value="">All endpoints</option>
            <option v-for="a in agents" :key="a.id" :value="a.id">{{ a.name }} · {{ a.hostname }}</option>
          </select>
        </div>
        <div class="inline wrap" style="gap: 18px">
          <label class="check"><input v-model="ruleForm.enabled" type="checkbox" /> Rule enabled</label>
          <label class="check"><input v-model="ruleForm.telegram" type="checkbox" /> Send channel notifications</label>
        </div>
      </div>
      <template #footer>
        <button class="btn" @click="showRule = false">Cancel</button>
        <button class="btn btn-primary" :disabled="savingRule" @click="saveRule">{{ savingRule ? 'Saving…' : editing ? 'Save rule' : 'Create rule' }}</button>
      </template>
    </Modal>
  </div>
</template>
