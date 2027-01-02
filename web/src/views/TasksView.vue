<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref } from 'vue'
import { RouterLink } from 'vue-router'
import Icon from '../components/Icon.vue'
import Modal from '../components/Modal.vue'
import { api } from '../api'
import { onLive } from '../live'
import { toast } from '../toast'
import { confirmDialog } from '../confirm'
import { canOperate } from '../session'
import { fmtDateTime, relative } from '../utils'

interface TaskItem {
  id: string
  source: 'deployment' | 'remote_action' | 'agent_update'
  category: 'deploy' | 'uninstall' | 'scan' | 'quick_fix' | 'remote' | 'security' | 'update'
  kind_label: string
  kind?: string
  title: string
  detail: string
  status: 'pending' | 'progress' | 'done' | 'failed' | 'cancelled'
  raw_status: string
  agent_id: string | null
  agent_name: string | null
  agent_hostname: string | null
  agent_os: string | null
  agent_online: boolean
  output: string
  created_by: string
  created_at: number
  updated_at: number
  can_retry: boolean
  can_cancel: boolean
}

interface TaskCounts {
  pending: number
  progress: number
  done: number
  failed: number
  cancelled: number
  active: number
  total: number
}

const operator = computed(() => canOperate())
const loading = ref(true)
const tasks = ref<TaskItem[]>([])
const counts = ref<TaskCounts>({
  pending: 0,
  progress: 0,
  done: 0,
  failed: 0,
  cancelled: 0,
  active: 0,
  total: 0,
})

const statusFilter = ref<'all' | 'pending' | 'progress' | 'done' | 'failed' | 'cancelled'>('all')
const categoryFilter = ref<string>('all')
const search = ref('')
const busyKey = ref('')
const retryingAll = ref(false)
const detailTask = ref<TaskItem | null>(null)

let offLive: (() => void) | undefined
let reloadTimer: number | undefined

const filtered = computed(() => {
  const q = search.value.trim().toLowerCase()
  return tasks.value.filter((t) => {
    if (statusFilter.value !== 'all' && t.status !== statusFilter.value) return false
    if (categoryFilter.value !== 'all' && t.category !== categoryFilter.value) return false
    if (!q) return true
    return (
      t.title.toLowerCase().includes(q) ||
      (t.detail || '').toLowerCase().includes(q) ||
      (t.agent_name || '').toLowerCase().includes(q) ||
      (t.agent_hostname || '').toLowerCase().includes(q) ||
      (t.kind_label || '').toLowerCase().includes(q) ||
      (t.output || '').toLowerCase().includes(q) ||
      (t.created_by || '').toLowerCase().includes(q)
    )
  })
})

function statusLabel(s: TaskItem['status']) {
  if (s === 'pending') return 'Pending'
  if (s === 'progress') return 'In Progress'
  if (s === 'done') return 'Done'
  if (s === 'failed') return 'Failed'
  return 'Cancelled'
}

function statusBadgeClass(s: TaskItem['status']) {
  if (s === 'pending') return 'badge-warning'
  if (s === 'progress') return 'badge-info'
  if (s === 'done') return 'badge-good'
  if (s === 'failed') return 'badge-critical'
  return 'badge-neutral'
}

function categoryBadgeClass(cat: TaskItem['category']) {
  if (cat === 'deploy') return 'badge-info'
  if (cat === 'uninstall') return 'badge-warning'
  if (cat === 'security') return 'badge-critical'
  if (cat === 'update') return 'badge-good'
  return 'badge-neutral'
}

async function load(quiet = false) {
  if (!quiet) loading.value = true
  try {
    const res = await api<{ counts: TaskCounts; tasks: TaskItem[] }>('/tasks?limit=200')
    tasks.value = Array.isArray(res.tasks) ? res.tasks : []
    if (res.counts) counts.value = res.counts
  } catch (e: any) {
    if (!quiet) toast(e?.message || 'Failed to load task notifications', 'error')
  } finally {
    loading.value = false
  }
}

async function retryTask(t: TaskItem) {
  if (!operator.value) return
  const key = `retry:${t.source}:${t.id}`
  busyKey.value = key
  try {
    await api('/tasks/retry', {
      method: 'POST',
      body: { source: t.source, id: t.id },
    })
    toast(`Task "${t.title}" re-queued for ${t.agent_name || t.agent_hostname || 'endpoint'}`)
    await load(true)
  } catch (e: any) {
    toast(e?.message || 'Failed to retry task', 'error')
  } finally {
    busyKey.value = ''
  }
}

async function retryAllFailed() {
  if (!operator.value || counts.value.failed <= 0) return
  const ok = await confirmDialog({
    title: 'Retry All Failed Tasks',
    message: `Re-queue all ${counts.value.failed} failed task${counts.value.failed === 1 ? '' : 's'} across your fleet?`,
    confirmText: 'Retry All',
    tone: 'primary',
  })
  if (!ok) return
  retryingAll.value = true
  try {
    const res = await api<{ retried: number }>('/tasks/retry-failed', { method: 'POST' })
    toast(`Re-queued ${res.retried} failed task${res.retried === 1 ? '' : 's'}`)
    await load(true)
  } catch (e: any) {
    toast(e?.message || 'Failed to retry tasks', 'error')
  } finally {
    retryingAll.value = false
  }
}

async function cancelTask(t: TaskItem) {
  if (!operator.value) return
  const ok = await confirmDialog({
    title: 'Cancel Pending Task',
    message: `Cancel queued task "${t.title}" on ${t.agent_name || t.agent_hostname || 'this endpoint'} before it runs?`,
    confirmText: 'Cancel Task',
    tone: 'warning',
  })
  if (!ok) return
  const key = `cancel:${t.source}:${t.id}`
  busyKey.value = key
  try {
    await api('/tasks/cancel', {
      method: 'POST',
      body: { source: t.source, id: t.id },
    })
    toast('Pending task cancelled')
    await load(true)
  } catch (e: any) {
    toast(e?.message || 'Failed to cancel task', 'error')
  } finally {
    busyKey.value = ''
  }
}

onMounted(() => {
  load(false)
  offLive = onLive((event) => {
    if (['deployments_changed', 'remote_action', 'software_updated', 'agent_updated'].includes(event.type)) {
      clearTimeout(reloadTimer)
      reloadTimer = window.setTimeout(() => load(true), 350)
    }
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
        <h1 class="page-title">Task Notifications</h1>
        <p class="page-sub">Live status of software deployments, silent uninstalls, remote actions, and agent updates across online and offline devices.</p>
      </div>
      <div class="page-actions">
        <button
          v-if="operator && counts.failed > 0"
          class="btn btn-primary"
          :disabled="retryingAll"
          @click="retryAllFailed"
        >
          <span v-if="retryingAll" class="spinner"></span>
          <Icon v-else name="refresh" :size="15" />
          Retry All Failed ({{ counts.failed }})
        </button>
        <button class="btn" @click="load(false)">
          <Icon name="refresh" :size="15" /> Refresh
        </button>
      </div>
    </div>

    <!-- Clickable Summary Strip -->
    <div class="grid cols-4 mb" style="gap: 12px">
      <button
        type="button"
        class="card task-kpi"
        :class="{ active: statusFilter === 'pending' }"
        @click="statusFilter = statusFilter === 'pending' ? 'all' : 'pending'"
      >
        <div class="task-kpi-label">
          <span class="badge badge-warning">Pending</span>
          <span class="faint" style="font-size: 11px">Queued</span>
        </div>
        <div class="task-kpi-val">{{ counts.pending }}</div>
      </button>

      <button
        type="button"
        class="card task-kpi"
        :class="{ active: statusFilter === 'progress' }"
        @click="statusFilter = statusFilter === 'progress' ? 'all' : 'progress'"
      >
        <div class="task-kpi-label">
          <span class="badge badge-info">In Progress</span>
          <span class="faint" style="font-size: 11px">Running</span>
        </div>
        <div class="task-kpi-val">{{ counts.progress }}</div>
      </button>

      <button
        type="button"
        class="card task-kpi"
        :class="{ active: statusFilter === 'done' }"
        @click="statusFilter = statusFilter === 'done' ? 'all' : 'done'"
      >
        <div class="task-kpi-label">
          <span class="badge badge-good">Done</span>
          <span class="faint" style="font-size: 11px">Completed</span>
        </div>
        <div class="task-kpi-val">{{ counts.done }}</div>
      </button>

      <button
        type="button"
        class="card task-kpi"
        :class="{ active: statusFilter === 'failed' }"
        @click="statusFilter = statusFilter === 'failed' ? 'all' : 'failed'"
      >
        <div class="task-kpi-label">
          <span class="badge badge-critical">Failed</span>
          <span class="faint" style="font-size: 11px">Retry available</span>
        </div>
        <div class="task-kpi-val" :style="{ color: counts.failed > 0 ? 'var(--crit)' : undefined }">{{ counts.failed }}</div>
      </button>
    </div>

    <!-- Unified Tasks Table -->
    <div class="card flush">
      <div class="card-head" style="padding-bottom: 14px">
        <div class="toolbar" style="width: 100%; flex-wrap: wrap; gap: 10px">
          <div class="search-box" style="flex: 1; min-width: 220px">
            <Icon name="search" />
            <input v-model="search" class="input" placeholder="Search computer, software, task, or output…" />
          </div>
          <select v-model="statusFilter" class="select" style="width: 150px">
            <option value="all">All states ({{ counts.total }})</option>
            <option value="pending">Pending ({{ counts.pending }})</option>
            <option value="progress">In Progress ({{ counts.progress }})</option>
            <option value="done">Done ({{ counts.done }})</option>
            <option value="failed">Failed ({{ counts.failed }})</option>
            <option value="cancelled">Cancelled ({{ counts.cancelled }})</option>
          </select>
          <select v-model="categoryFilter" class="select" style="width: 170px">
            <option value="all">All task types</option>
            <option value="deploy">Software Deploy</option>
            <option value="uninstall">Silent Uninstall</option>
            <option value="quick_fix">Quick Fix</option>
            <option value="scan">Software Scan</option>
            <option value="remote">Remote Shell / Portal</option>
            <option value="security">Network Isolation</option>
            <option value="update">Agent Updates</option>
          </select>
          <span class="faint" style="font-size: 12px; margin-left: auto">{{ filtered.length }} tasks</span>
        </div>
      </div>

      <div class="table-wrap">
        <table class="data">
          <thead>
            <tr>
              <th>State</th>
              <th>Type</th>
              <th>Task</th>
              <th>Endpoint</th>
              <th>Result / Note</th>
              <th>Updated</th>
              <th class="right">Actions</th>
            </tr>
          </thead>
          <tbody>
            <tr v-if="loading">
              <td colspan="7"><div class="empty"><span class="spinner"></span> Loading tasks…</div></td>
            </tr>
            <tr v-else-if="!filtered.length">
              <td colspan="7">
                <div class="empty">
                  <Icon name="activity" />
                  <div style="font-weight: 600; color: var(--text)">No tasks to show</div>
                  <p style="max-width: 420px; margin: 6px auto 0">
                    Software deployments, silent uninstalls, quick fixes, and agent updates will appear here in real time.
                  </p>
                </div>
              </td>
            </tr>
            <tr v-for="t in filtered" :key="`${t.source}:${t.id}`">
              <td class="nowrap">
                <span class="badge" :class="statusBadgeClass(t.status)">
                  <span v-if="t.status === 'progress'" class="spinner" style="width: 10px; height: 10px; border-width: 1.5px"></span>
                  {{ statusLabel(t.status) }}
                </span>
              </td>
              <td class="nowrap">
                <span class="badge" :class="categoryBadgeClass(t.category)" style="font-size: 10.5px">
                  {{ t.kind_label }}
                </span>
              </td>
              <td style="max-width: 280px">
                <div class="cell-main truncate" :title="t.title">{{ t.title }}</div>
                <div v-if="t.status === 'pending' && !t.agent_online" class="cell-sub" style="color: var(--warn)">
                  Device offline — runs automatically on reconnect
                </div>
                <div v-else class="cell-sub">by {{ t.created_by }}</div>
              </td>
              <td class="nowrap">
                <RouterLink
                  v-if="t.agent_id"
                  :to="`/endpoints/${t.agent_id}`"
                  class="inline"
                  style="gap: 6px; color: var(--text); font-weight: 500"
                >
                  <span class="status-dot" :class="{ online: t.agent_online }"></span>
                  <span>{{ t.agent_name || t.agent_hostname || 'Unknown' }}</span>
                </RouterLink>
                <span v-else class="faint">—</span>
              </td>
              <td style="max-width: 280px">
                <button
                  v-if="t.output"
                  type="button"
                  class="task-output-preview mono"
                  :title="t.output"
                  @click="detailTask = t"
                >
                  {{ t.output }}
                </button>
                <span v-else class="faint" style="font-size: 12px">{{ t.detail || '—' }}</span>
              </td>
              <td class="mono faint nowrap" :title="fmtDateTime(t.updated_at)">
                {{ relative(t.updated_at) }}
              </td>
              <td class="right nowrap">
                <div class="cell-actions">
                  <button
                    v-if="operator && t.can_retry"
                    class="btn btn-sm btn-primary"
                    :disabled="busyKey === `retry:${t.source}:${t.id}`"
                    @click="retryTask(t)"
                  >
                    <span v-if="busyKey === `retry:${t.source}:${t.id}`" class="spinner"></span>
                    <Icon v-else name="refresh" :size="12" />
                    Retry
                  </button>
                  <button
                    v-if="operator && t.can_cancel"
                    class="btn btn-sm"
                    :disabled="busyKey === `cancel:${t.source}:${t.id}`"
                    @click="cancelTask(t)"
                  >
                    Cancel
                  </button>
                  <button
                    v-if="t.output"
                    class="btn btn-sm"
                    title="Inspect full output"
                    @click="detailTask = t"
                  >
                    Log
                  </button>
                </div>
              </td>
            </tr>
          </tbody>
        </table>
      </div>
    </div>

    <!-- Task Output Detail Modal -->
    <Modal
      :open="!!detailTask"
      :title="detailTask ? `${detailTask.kind_label} · ${detailTask.title}` : ''"
      :subtitle="detailTask ? `${detailTask.agent_name || detailTask.agent_hostname || 'Endpoint'} · ${statusLabel(detailTask.status)} · ${fmtDateTime(detailTask.updated_at)}` : ''"
      width="620px"
      @close="detailTask = null"
    >
      <div v-if="detailTask">
        <div class="ps-console">
          <div class="ps-bar">
            <span>{{ detailTask.source === 'deployment' ? 'Deployment Output' : 'Agent Output' }}</span>
            <span>{{ detailTask.raw_status }}</span>
          </div>
          <div class="ps-output" style="max-height: 320px; white-space: pre-wrap">
            {{ detailTask.output || detailTask.detail || 'No output recorded.' }}
          </div>
        </div>
      </div>
      <template #footer>
        <button class="btn" @click="detailTask = null">Close</button>
        <button
          v-if="detailTask && operator && detailTask.can_retry"
          class="btn btn-primary"
          @click="retryTask(detailTask).then(() => (detailTask = null))"
        >
          <Icon name="refresh" :size="14" /> Retry Task
        </button>
      </template>
    </Modal>
  </div>
</template>

<style scoped>
.task-kpi {
  text-align: left;
  padding: 14px 16px;
  cursor: pointer;
  transition: border-color 0.15s ease, transform 0.15s ease;
}
.task-kpi:hover {
  border-color: var(--primary);
}
.task-kpi.active {
  border-color: var(--primary);
  box-shadow: 0 0 0 2px color-mix(in srgb, var(--primary) 18%, transparent);
}
.task-kpi-label {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  margin-bottom: 10px;
}
.task-kpi-val {
  font-size: 26px;
  font-weight: 700;
  line-height: 1.1;
  color: var(--text);
}
.task-output-preview {
  display: block;
  max-width: 100%;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  background: transparent;
  border: 0;
  padding: 0;
  color: var(--muted);
  font-size: 11.5px;
  cursor: pointer;
  text-align: left;
}
.task-output-preview:hover {
  color: var(--text);
  text-decoration: underline;
}
</style>
