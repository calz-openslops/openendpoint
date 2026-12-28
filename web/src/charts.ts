import { theme } from './theme'

export interface ChartPalette {
  primary: string
  primarySoft: string
  secondary: string
  accent: string
  text: string
  muted: string
  faint: string
  grid: string
  axisLine: string
  tooltipBg: string
  tooltipBorder: string
  tooltipText: string
  pieBorder: string
  good: string
  warn: string
  crit: string
  security: string
  info: string
  violet: string
  orange: string
}

export function getPalette(): ChartPalette {
  if (theme.mode === 'dark') {
    return {
      primary: '#d46b8e',
      primarySoft: '#853953',
      secondary: '#e57a34',
      accent: '#22b45a',
      text: '#f4f6f3',
      muted: '#b5bbb3',
      faint: '#8b918a',
      grid: 'rgba(244,246,243,0.09)',
      axisLine: 'rgba(244,246,243,0.16)',
      tooltipBg: 'rgba(30,30,30,0.96)',
      tooltipBorder: 'rgba(244,246,243,0.18)',
      tooltipText: '#f4f6f3',
      pieBorder: '#2C2C2C',
      good: '#22b45a',
      warn: '#f09446',
      crit: '#f87171',
      security: '#c084fc',
      info: '#83D7EA',
      violet: '#93a5ff',
      orange: '#ca5b12',
    }
  }
  return {
    primary: '#0e8ba6',
    primarySoft: '#83D7EA',
    secondary: '#EE8137',
    accent: '#22b45a',
    text: '#0A0C09',
    muted: '#4b554e',
    faint: '#758079',
    grid: 'rgba(10,12,9,0.08)',
    axisLine: 'rgba(10,12,9,0.16)',
    tooltipBg: 'rgba(255,255,255,0.97)',
    tooltipBorder: 'rgba(10,12,9,0.14)',
    tooltipText: '#0A0C09',
    pieBorder: '#ffffff',
    good: '#16a34a',
    warn: '#EE8137',
    crit: '#dc2626',
    security: '#7c3aed',
    info: '#0284c7',
    violet: '#6366f1',
    orange: '#ea580c',
  }
}

export function getSeriesColors(): string[] {
  if (theme.mode === 'dark') {
    return [
      '#d46b8e',
      '#22b45a',
      '#e57a34',
      '#83D7EA',
      '#c084fc',
      '#93a5ff',
      '#f87171',
      '#f0b446',
      '#4ade80',
      '#60a5fa',
    ]
  }
  return [
    '#0e8ba6',
    '#EE8137',
    '#22b45a',
    '#7c3aed',
    '#0284c7',
    '#dc2626',
    '#6366f1',
    '#d97706',
    '#0d9488',
    '#db2777',
  ]
}

export function baseOption(): any {
  const c = getPalette()
  return {
    color: getSeriesColors(),
    backgroundColor: 'transparent',
    textStyle: { fontFamily: 'Inter, Segoe UI, sans-serif', color: c.muted, fontSize: 11 },
    animationDuration: 450,
    grid: { left: 46, right: 18, top: 36, bottom: 30, containLabel: false },
    tooltip: {
      trigger: 'axis',
      backgroundColor: c.tooltipBg,
      borderColor: c.tooltipBorder,
      borderWidth: 1,
      textStyle: { color: c.tooltipText, fontSize: 12 },
      axisPointer: { type: 'cross', lineStyle: { color: c.axisLine } },
    },
    legend: {
      top: 4,
      right: 8,
      icon: 'roundRect',
      itemWidth: 8,
      itemHeight: 8,
      textStyle: { color: c.muted, fontSize: 11 },
    },
  }
}

export function timeAxis(spanMs = 86400000): any {
  const c = getPalette()
  return {
    type: 'time',
    axisLine: { lineStyle: { color: c.axisLine } },
    axisTick: { show: false },
    axisLabel: {
      color: c.faint,
      fontSize: 10.5,
      hideOverlap: true,
      formatter: (value: number) => {
        const d = new Date(value)
        if (spanMs > 3 * 86400000) return d.toLocaleDateString([], { month: 'short', day: '2-digit' })
        return d.toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' })
      },
    },
    splitLine: { show: false },
  }
}

export function valueAxis(name = '', formatter?: (v: number) => string): any {
  const c = getPalette()
  return {
    type: 'value',
    name,
    nameTextStyle: { color: c.faint, fontSize: 10, padding: [0, 0, 4, 0] },
    axisLine: { show: false },
    axisTick: { show: false },
    axisLabel: { color: c.faint, fontSize: 10.5, formatter: formatter as any },
    splitLine: { lineStyle: { color: c.grid, type: 'dashed' } },
  }
}

export function categoryAxis(data: string[]): any {
  const c = getPalette()
  return {
    type: 'category',
    data,
    axisLine: { lineStyle: { color: c.axisLine } },
    axisTick: { show: false },
    axisLabel: { color: c.faint, fontSize: 10.5, hideOverlap: true },
    splitLine: { show: false },
  }
}

export function lineSeries(name: string, data: any[], color: string, area = false, yAxisIndex = 0): any {
  return {
    name,
    type: 'line',
    data,
    yAxisIndex,
    smooth: 0.22,
    symbol: 'none',
    connectNulls: true,
    lineStyle: { width: 2.2, color },
    itemStyle: { color },
    areaStyle: area
      ? {
          opacity: 0.85,
          color: {
            type: 'linear',
            x: 0,
            y: 0,
            x2: 0,
            y2: 1,
            colorStops: [
              { offset: 0, color: hexAlpha(color, 0.24) },
              { offset: 1, color: hexAlpha(color, 0.01) },
            ],
          },
        }
      : undefined,
  }
}

export function barSeries(name: string, data: any[], color: string, yAxisIndex = 0, horizontal = false): any {
  return {
    name,
    type: 'bar',
    data,
    yAxisIndex,
    barMaxWidth: horizontal ? 14 : 22,
    itemStyle: {
      color: {
        type: 'linear',
        x: 0,
        y: 0,
        x2: horizontal ? 1 : 0,
        y2: horizontal ? 0 : 1,
        colorStops: [
          { offset: 0, color: hexAlpha(color, 0.95) },
          { offset: 1, color: hexAlpha(color, 0.42) },
        ],
      },
      borderRadius: horizontal ? [0, 4, 4, 0] : [4, 4, 0, 0],
    },
  }
}

export function stepSeries(name: string, data: any[], color: string, yAxisIndex = 0): any {
  return {
    name,
    type: 'line',
    step: 'end',
    data,
    yAxisIndex,
    symbol: 'none',
    connectNulls: true,
    lineStyle: { width: 2.1, color },
    itemStyle: { color },
  }
}

export function gaugeOption(
  label: string,
  value: number | null | undefined,
  max: number,
  unit: string,
  color: string,
  detailFormatter?: (v: number) => string,
): any {
  const c = getPalette()
  const safeVal = typeof value === 'number' && Number.isFinite(value) ? value : 0
  const hasVal = typeof value === 'number' && Number.isFinite(value)
  return {
    backgroundColor: 'transparent',
    textStyle: { fontFamily: 'Inter, Segoe UI, sans-serif', color: c.muted },
    series: [
      {
        type: 'gauge',
        startAngle: 205,
        endAngle: -25,
        min: 0,
        max: Math.max(max, safeVal || 100),
        radius: '88%',
        center: ['50%', '58%'],
        progress: {
          show: true,
          roundCap: true,
          width: 12,
          itemStyle: { color },
        },
        axisLine: {
          roundCap: true,
          lineStyle: { width: 12, color: [[1, c.grid]] },
        },
        pointer: { show: false },
        axisTick: { show: false },
        splitLine: { show: false },
        axisLabel: { show: false },
        title: {
          show: true,
          offsetCenter: [0, '32%'],
          color: c.muted,
          fontSize: 12,
        },
        detail: {
          valueAnimation: true,
          offsetCenter: [0, '-4%'],
          fontSize: 26,
          fontWeight: 700,
          fontFamily: 'JetBrains Mono, ui-monospace, monospace',
          color: c.text,
          formatter: () => {
            if (!hasVal) return '—'
            return detailFormatter ? detailFormatter(safeVal) : `${safeVal.toFixed(1)}${unit}`
          },
        },
        data: [{ value: hasVal ? safeVal : 0, name: label }],
      },
    ],
  }
}

export function hexAlpha(hex: string, alpha: number): string {
  const h = hex.replace('#', '')
  const r = parseInt(h.slice(0, 2), 16)
  const g = parseInt(h.slice(2, 4), 16)
  const b = parseInt(h.slice(4, 6), 16)
  return `rgba(${r},${g},${b},${alpha})`
}

export function tooltipTimeFormatter(series: any[] = []): any {
  return (params: any) => {
    const c = getPalette()
    const list = Array.isArray(params) ? params : [params]
    if (!list.length) return ''
    const time = new Date(list[0].value?.[0] ?? list[0].value?.[1] ?? 0).toLocaleString([], {
      month: 'short',
      day: '2-digit',
      hour: '2-digit',
      minute: '2-digit',
      second: '2-digit',
    })
    const rows = list
      .map((p: any) => {
        const value = Array.isArray(p.value) ? p.value[p.value.length - 1] : p.value
        const fmt = series[p.seriesIndex]?.valueFormatter
        return `<div style="display:flex;justify-content:space-between;gap:22px;margin-top:4px">
          <span>${p.marker} ${p.seriesName}</span>
          <b style="font-family:monospace">${fmt ? fmt(value) : value}</b>
        </div>`
      })
      .join('')
    return `<div style="font-size:11px;color:${c.muted}">${time}</div>${rows}`
  }
}
