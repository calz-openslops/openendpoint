export const COLORS = {
  teal: '#23a4b8',
  tealDim: '#167d8d',
  ice: '#b9e4e8',
  text: '#eeeeee',
  muted: '#8fb3bd',
  faint: '#5f8792',
  grid: 'rgba(185,228,232,0.09)',
  good: '#3dd6a8',
  warn: '#f2b45c',
  crit: '#ff6b70',
  security: '#c58bff',
  info: '#6fb9ff',
  violet: '#8b9dff',
  orange: '#ff9f6b',
}

export const SERIES_COLORS = [
  '#23a4b8',
  '#b9e4e8',
  '#3dd6a8',
  '#c58bff',
  '#f2b45c',
  '#6fb9ff',
  '#ff6b70',
  '#8b9dff',
  '#ff9f6b',
  '#72e0d0',
]

export function baseOption(): any {
  return {
    color: SERIES_COLORS,
    backgroundColor: 'transparent',
    textStyle: { fontFamily: 'Inter, Segoe UI, sans-serif', color: COLORS.muted, fontSize: 11 },
    animationDuration: 500,
    grid: { left: 44, right: 18, top: 36, bottom: 30, containLabel: false },
    tooltip: {
      trigger: 'axis',
      backgroundColor: 'rgba(5,20,31,0.95)',
      borderColor: 'rgba(185,228,232,0.22)',
      borderWidth: 1,
      textStyle: { color: COLORS.ice, fontSize: 12 },
      axisPointer: { type: 'cross', lineStyle: { color: 'rgba(185,228,232,0.22)' } },
    },
    legend: {
      top: 4,
      right: 8,
      icon: 'roundRect',
      itemWidth: 8,
      itemHeight: 8,
      textStyle: { color: COLORS.muted, fontSize: 11 },
    },
  }
}

export function timeAxis(spanMs = 86400000): any {
  return {
    type: 'time',
    axisLine: { lineStyle: { color: 'rgba(185,228,232,0.14)' } },
    axisTick: { show: false },
    axisLabel: {
      color: COLORS.faint,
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
  return {
    type: 'value',
    name,
    nameTextStyle: { color: COLORS.faint, fontSize: 10, padding: [0, 0, 4, 0] },
    axisLine: { show: false },
    axisTick: { show: false },
    axisLabel: { color: COLORS.faint, fontSize: 10.5, formatter: formatter as any },
    splitLine: { lineStyle: { color: COLORS.grid, type: 'dashed' } },
  }
}

export function categoryAxis(data: string[]): any {
  return {
    type: 'category',
    data,
    axisLine: { lineStyle: { color: 'rgba(185,228,232,0.14)' } },
    axisTick: { show: false },
    axisLabel: { color: COLORS.faint, fontSize: 10.5, hideOverlap: true },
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
    lineStyle: { width: 2, color },
    itemStyle: { color },
    areaStyle: area
      ? {
          opacity: 0.9,
          color: {
            type: 'linear',
            x: 0,
            y: 0,
            x2: 0,
            y2: 1,
            colorStops: [
              { offset: 0, color: hexAlpha(color, 0.28) },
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
        x: horizontal ? 0 : 0,
        y: horizontal ? 0 : 0,
        x2: horizontal ? 1 : 0,
        y2: horizontal ? 0 : 1,
        colorStops: [
          { offset: 0, color: hexAlpha(color, 0.95) },
          { offset: 1, color: hexAlpha(color, 0.35) },
        ],
      },
      borderRadius: horizontal ? [0, 4, 4, 0] : [4, 4, 0, 0],
    },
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
    return `<div style="font-size:11px;color:#8fb3bd">${time}</div>${rows}`
  }
}
