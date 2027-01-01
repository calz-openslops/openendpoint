export interface SessionUser { username: string; role: string; id?: string; totp_enabled?: boolean }

export interface User {
  id: string
  username: string
  role: string
  created_at: number
  last_login: number | null
  disabled: boolean
  totp_enabled?: boolean
}

export interface MacEntry {
  interface?: string
  mac: string
  ip?: string
}

export interface StorageDrive {
  model?: string
  kind?: string
  size_bytes?: number
  interface?: string
}

export interface StorageDriveTelemetry {
  id: string
  model: string
  kind: string
  interface: string
  mounts: string[]
  total_bytes: number
  used_bytes: number | null
  volume_total_bytes: number | null
  usage_pct: number | null
  temp_c: number | null
  lifespan_pct: number | null
  health_status: string
  power_on_hours: number | null
  io_errors: number | null
  read_bps: number | null
  write_bps: number | null
  busy_pct: number | null
}

export interface GpuDeviceTelemetry {
  index: number
  name: string
  kind: string
  vendor: string
  pct: number | null
  temp_c: number | null
  power_w: number | null
  vram_used_bytes: number | null
  vram_total_bytes: number | null
}

export interface MonitorInfo {
  name?: string
  port?: string
  resolution?: string
  serial?: string
}

export interface InventoryColumn {
  id: string
  col_key: string
  label: string
  data_source: string
  col_type: 'text' | 'number' | 'currency' | 'date' | 'readonly' | string
  width_px: number
  position: number
  visible: boolean
  created_at: number
}

export interface InventoryAutoRule {
  id: string
  name: string
  match_field: 'hostname' | 'mac' | 'os' | 'tag' | string
  match_value: string
  organization: string
  location: string
  department: string
  enabled: boolean
  created_at: number
}

export interface MapDevice {
  id: string
  name: string
  hostname: string
  os: string
  arch: string
  version: string
  disabled: boolean
  online: boolean
  last_seen: number | null
  last_ip: string
  connected_via: string
  organization: string
  location: string
  department: string
  assigned_user: string
  category: string
  last_lat: number | null
  last_lng: number | null
  location_accuracy_m: number | null
  location_source: string
  location_label: string
  location_isp: string
  location_updated_at: number | null
  is_missing: boolean
  missing_note: string
  missing_marked_at: number | null
  battery_pct: number | null
}

export interface MapHistoryPoint {
  id: number
  lat: number
  lng: number
  accuracy_m: number | null
  source: string
  label: string
  ip: string
  isp: string
  ts: number
}

export interface HardwarePart {
  id: number
  agent_id: string
  part_type: 'monitor' | 'cpu' | 'gpu' | 'ram' | 'storage' | string
  part_key: string
  part_label: string
  meta: Record<string, any>
  status: 'active' | 'pending_removal' | 'archived' | string
  first_seen_at: number
  last_seen_at: number
  missing_since: number | null
}

export interface HardwareHistoryItem {
  id: number
  agent_id: string
  part_type: 'monitor' | 'cpu' | 'gpu' | 'ram' | 'storage' | string
  change_type: 'replaced' | 'upgraded' | 'removed' | 'added' | string
  old_label: string
  new_label: string
  old_meta: Record<string, any>
  new_meta: Record<string, any>
  first_seen_at: number | null
  last_seen_at: number | null
  recorded_at: number
  note: string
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
  pending_update: boolean
  update_status?: {
    from_version?: string
    to_version?: string
    success?: boolean
    message?: string
    ts?: number
  } | null
  disabled: boolean
  notes: string
  organization?: string
  location?: string
  department?: string
  assigned_user?: string
  asset_tag?: string
  mac_addresses?: Array<MacEntry | string>
  computer_model?: string
  cpu_model?: string
  gpu_model?: string
  ram_detail?: string
  storage_drives?: StorageDrive[]
  storage_health?: StorageDriveTelemetry[]
  gpu_telemetry?: GpuDeviceTelemetry[]
  monitors?: MonitorInfo[]
  inventory_synced_at?: number | null
  custom_fields?: Record<string, string>
  last_ip?: string
  connected_via?: string
  hardware_id?: string
  serial_number?: string
  network_isolated?: boolean
  isolated_at?: number | null
  isolated_by?: string
  isolated_reason?: string
  trashed_at?: number | null
  trashed_by?: string
  trash_reason?: string
  self_destruct_requested_at?: number | null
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
  battery_pct?: number | null
  battery_health_pct?: number | null
  battery_cycles?: number | null
  battery_state?: string | null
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
  event_id?: string | null
  template_id?: string | null
  threat_level?: 'low' | 'high' | 'emergency' | string | null
  alert_suppressed?: boolean
  template_title?: string | null
  template_explanation?: string | null
  template_action?: string | null
}

export interface LogTemplate {
  id: string
  event_id: string
  platform: string
  title: string
  match_source: string
  match_pattern: string
  threat_level: 'low' | 'high' | 'emergency'
  explanation: string
  recommended_action: string
  alert_enabled: boolean
  builtin: boolean
  created_at: number
  updated_at: number
}

export interface LogIgnoreRule {
  id: string
  name: string
  agent_id: string | null
  agent_name: string | null
  template_id: string | null
  template_title: string | null
  event_id: string
  match_source: string
  match_text: string
  reason: string
  enabled: boolean
  created_by: string
  created_at: number
}

export interface Rule {
  id: string
  name: string
  kind: string
  operator: string
  threshold: number
  severity: string
  cooldown_secs: number
  enabled: boolean
  agent_id: string | null
  telegram: boolean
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
  battery_pct?: number | null
  battery_health_pct?: number | null
}

export interface MetricStat {
  min: number | null
  avg: number | null
  peak: number | null
}

export interface AgentMetricsStats {
  samples: number
  cpu_pct: MetricStat
  mem_pct: MetricStat
  gpu_pct: MetricStat
  cpu_temp_c: MetricStat
  gpu_temp_c: MetricStat
  system_power_w: MetricStat
  battery_pct: MetricStat
  battery_health_pct: MetricStat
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

export interface HealthInfo {
  status: string
  version: string
  setup_required: boolean
  uptime_secs: number
  site_name: string
  database?: string
  redis?: string
}
