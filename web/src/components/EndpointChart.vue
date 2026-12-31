<script setup lang="ts">
import { onBeforeUnmount, onMounted, ref, watch } from 'vue'
import * as echarts from 'echarts/core'
import { LineChart, BarChart, PieChart, GaugeChart } from 'echarts/charts'
import {
  GridComponent,
  TooltipComponent,
  LegendComponent,
  DataZoomComponent,
  MarkLineComponent,
  GraphicComponent,
} from 'echarts/components'
import { CanvasRenderer } from 'echarts/renderers'
import { theme } from '../theme'

echarts.use([
  LineChart,
  BarChart,
  PieChart,
  GaugeChart,
  GridComponent,
  TooltipComponent,
  LegendComponent,
  DataZoomComponent,
  MarkLineComponent,
  GraphicComponent,
  CanvasRenderer,
])

const props = withDefaults(defineProps<{ option: any; height?: string }>(), { height: '280px' })
const el = ref<HTMLDivElement | null>(null)
let chart: echarts.ECharts | null = null
let observer: ResizeObserver | null = null
let lastTheme = ''
let lastShape = ''

function optionShape(opt: any): string {
  if (!opt || typeof opt !== 'object') return ''
  const series = Array.isArray(opt.series) ? opt.series : opt.series ? [opt.series] : []
  const types = series.map((s: any) => `${s?.type || ''}:${s?.step ? 'step' : ''}:${s?.areaStyle ? 'area' : ''}`).join('|')
  const xType = opt.xAxis?.type || ''
  return `${types}::${xType}`
}

function render() {
  if (!el.value) return
  if (!chart) chart = echarts.init(el.value, undefined, { renderer: 'canvas' })
  const opt = props.option || {}
  const shape = optionShape(opt)
  const needsReplace = lastTheme !== theme.mode || lastShape !== shape
  lastTheme = theme.mode
  lastShape = shape
  chart.setOption(
    {
      animation: needsReplace,
      animationDuration: 220,
      animationDurationUpdate: 120,
      ...opt,
    },
    needsReplace,
    true,
  )
}

onMounted(() => {
  render()
  observer = new ResizeObserver(() => chart?.resize())
  if (el.value) observer.observe(el.value)
})

watch(
  () => [props.option, theme.mode],
  () => render(),
  { deep: true },
)

onBeforeUnmount(() => {
  observer?.disconnect()
  chart?.dispose()
  chart = null
})
</script>

<template>
  <div ref="el" class="chart" :style="{ height }"></div>
</template>
