export interface SessionUser { username: string; role: string; id?: string }

export interface User {
  id: string
  username: string
  role: string
  created_at: number
  last_login: number | null
  disabled: boolean
}

export interface Agent {
  id: string
  name: string
  hostname: string
  os: string
  platform: string
  arch: string
  version: string
  tags: string[]
  last_seen: number | null
  enrolled_at: number
  pending_update: number
  disabled: number
  notes: string
  online: boolean
  cpu_pct: number | null
  mem_pct: number | null
  mem_used: number | null
  mem_total: number | null
  cpu_temp_c: number | null
  gpu_temp_c: number | null
  gpu_pct: number | null
  system_power_w: number | null
  cpu_power_w: number | null
  gpu_power_w: number | null
  net_rx_bps: number | null
  net_tx_bps: number | null
  disk_used: number | null
  disk_total: number | null
  disk_pct: number | null
  uptime_s: number | null
  fps_avg: number | null
  fps_low1: number | null
  stats?: { logs: number; open_alerts: number; metrics: number }
}

export interface Alert {
  id: string
  agent_id: string | null
  agent_name: string | null
  agent_hostname: string | null
  rule_id: string | null
  severity: string
  title: string
  message: string
  status: string
  created_at: number
  acknowledged_at: number | null
  resolved_at: number | null
  resolved_by?: string | null
  resolution_note?: string | null
  meta?: Record<string, any>
}

export interface LogEntry {
  id: number
  agent_id: string | null
  agent_name: string | null
  ts: number
  source: string
  severity: string
  category: string
  message: string
}

export interface Rule {
  id: string
  name: string
  kind: string
  operator: string
  threshold: number
  severity: string
  cooldown_secs: number
  enabled: number
  agent_id: string | null
  telegram: number
  created_at: number
}

export interface MetricPoint {
  ts: number
  cpu_pct: number | null
  mem_pct: number | null
  cpu_temp_c: number | null
  gpu_temp_c: number | null
  gpu_pct: number | null
  cpu_power_w: number | null
  gpu_power_w: number | null
  system_power_w: number | null
  net_rx_bps: number | null
  net_tx_bps: number | null
  disk_read_bps: number | null
  disk_write_bps: number | null
  disk_pct: number | null
  fps_avg: number | null
  fps_max: number | null
  fps_low1: number | null
}

export interface PowerAgentTotals {
  agent_id: string
  name: string
  hostname: string
  samples: number
  runtime_seconds: number
  cpu_pct_mean: number | null
  mem_pct_mean: number | null
  cpu_temp_mean: number | null
  cpu_temp_max: number | null
  gpu_temp_mean: number | null
  gpu_temp_max: number | null
  cpu_power_mean_w: number
  gpu_power_mean_w: number
  system_power_mean_w: number
  system_power_peak_w: number | null
  cpu_kwh: number
  gpu_kwh: number
  total_kwh: number
  cost: number
  fps_avg_mean: number | null
  fps_max: number | null
  fps_low1: number | null
}

export interface PowerReport {
  range: { from: number; to: number }
  bucket_ms: number
  bucket_label: string
  electricity_rate: number
  currency: string
  totals: { kwh: number; cost: number; cpu_kwh: number; gpu_kwh: number; agents: number; samples: number }
  overall: {
    samples: number
    runtime_seconds: number
    cpu_pct_mean: number | null
    mem_pct_mean: number | null
    cpu_temp_mean: number | null
    cpu_temp_max: number | null
    gpu_temp_mean: number | null
    gpu_temp_max: number | null
    cpu_mean_w: number
    gpu_mean_w: number
    system_mean_w: number
    system_peak_w: number | null
    cpu_kwh: number
    gpu_kwh: number
    total_kwh: number
  }
  agents: PowerAgentTotals[]
  series: Array<{
    ts: number
    kwh: number
    cost: number
    cpu_mean_w: number | null
    gpu_mean_w: number | null
    system_mean_w: number | null
    system_peak_w: number | null
    cpu_pct: number | null
    mem_pct: number | null
    cpu_temp_c: number | null
    gpu_temp_c: number | null
  }>
}

export interface AgentVersion {
  id: string
  version: string
  platform: string
  arch: string
  filename: string
  sha256: string
  size: number
  notes: string
  is_latest: boolean
  created_at: number
}
