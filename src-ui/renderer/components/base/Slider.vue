<template>
  <div :class="[$style.slider, { [$style.disabled]: disabled }, className]">
    <div
      ref="trackRef"
      :class="$style.trackArea"
      role="slider"
      :tabindex="disabled ? -1 : 0"
      :aria-label="ariaLabel"
      :aria-valuemin="min"
      :aria-valuemax="max"
      :aria-valuenow="steppedValue"
      :aria-valuetext="valueText"
      :aria-disabled="disabled"
      @mousedown="handleTrackDown"
      @keydown="handleKeydown"
    >
      <div :class="$style.track">
        <div :class="$style.trackFill" :style="{ width: fillPercent + '%' }" />
      </div>
      <div :class="$style.thumb" :style="{ left: fillPercent + '%' }" />
    </div>
    <div v-if="resolvedLabels.length" :class="$style.labels">
      <button
        v-for="item in resolvedLabels"
        :key="item.index"
        type="button"
        :class="[$style.label, { [$style.active]: item.value === steppedValue }]"
        :style="{ left: item.percent + '%' }"
        :disabled="disabled"
        @click="handleLabelClick(item.value)"
      >{{ item.label }}</button>
    </div>
  </div>
</template>

<script>
import { computed, ref, onMounted, onBeforeUnmount } from '@common/utils/vueTools'

export default {
  props: {
    className: {
      type: String,
      default: '',
    },
    modelValue: {
      type: Number,
      required: true,
    },
    min: {
      type: Number,
      required: true,
    },
    max: {
      type: Number,
      required: true,
    },
    step: {
      type: Number,
      default: 1,
    },
    labels: {
      type: Array,
      default: () => [],
    },
    ariaLabel: {
      type: String,
      default: undefined,
    },
    disabled: {
      type: Boolean,
      default: false,
    },
  },
  emits: ['update:modelValue', 'change'],
  setup(props, { emit }) {
    const trackRef = ref(null)
    let dragging = false

    const range = () => Math.max(0, props.max - props.min)
    const stepSize = () => (props.step > 0 ? props.step : 1)
    const stepCount = computed(() => {
      const r = range()
      return r > 0 ? Math.round(r / stepSize()) : 0
    })

    const normalizeValue = raw => {
      const value = Number.isFinite(raw) ? raw : props.min
      const clamped = Math.min(props.max, Math.max(props.min, value))
      const stepped = Math.round((clamped - props.min) / stepSize()) * stepSize() + props.min
      return Number(stepped.toFixed(10))
    }

    const steppedValue = computed(() => normalizeValue(Number(props.modelValue)))

    const fillPercent = computed(() => {
      const r = range()
      if (r <= 0) return 0
      const ratio = Math.min(1, Math.max(0, (steppedValue.value - props.min) / r))
      return Number((ratio * 100).toFixed(4))
    })

    const resolvedLabels = computed(() => {
      const labels = Array.isArray(props.labels) ? props.labels : []
      if (!labels.length) return []
      const count = stepCount.value
      const list = []
      for (let i = 0; i <= count; i++) {
        if (labels[i] == null) continue
        list.push({
          index: i,
          value: props.min + i * stepSize(),
          label: String(labels[i]),
          percent: count === 0 ? 0 : Number(((i / count) * 100).toFixed(4)),
        })
      }
      return list
    })

    const valueText = computed(() => {
      const item = resolvedLabels.value.find(item => item.value === steppedValue.value)
      return item ? item.label : String(steppedValue.value)
    })

    const emitValue = raw => {
      if (props.disabled) return
      const next = normalizeValue(raw)
      if (next === steppedValue.value) return
      emit('update:modelValue', next)
      emit('change', next)
    }

    const updateFromClientX = clientX => {
      const el = trackRef.value
      if (el == null) return
      const rect = el.getBoundingClientRect()
      if (rect.width <= 0) return
      const ratio = Math.min(1, Math.max(0, (clientX - rect.left) / rect.width))
      emitValue(props.min + ratio * range())
    }

    const handleTrackDown = event => {
      if (props.disabled) return
      if (event.preventDefault) event.preventDefault()
      dragging = true
      updateFromClientX(event.clientX)
    }
    const handleMouseMove = event => {
      if (!dragging) return
      updateFromClientX(event.clientX)
    }
    const handleMouseUp = () => {
      dragging = false
    }

    onMounted(() => {
      document.addEventListener('mousemove', handleMouseMove)
      document.addEventListener('mouseup', handleMouseUp)
    })
    onBeforeUnmount(() => {
      document.removeEventListener('mousemove', handleMouseMove)
      document.removeEventListener('mouseup', handleMouseUp)
    })

    const handleKeydown = event => {
      if (props.disabled) return
      const step = stepSize()
      let next
      switch (event.key) {
        case 'ArrowLeft':
        case 'ArrowDown':
          next = steppedValue.value - step
          break
        case 'ArrowRight':
        case 'ArrowUp':
          next = steppedValue.value + step
          break
        case 'Home':
          next = props.min
          break
        case 'End':
          next = props.max
          break
        default:
          return
      }
      if (event.preventDefault) event.preventDefault()
      emitValue(next)
    }

    const handleLabelClick = value => {
      emitValue(value)
    }

    return {
      trackRef,
      steppedValue,
      fillPercent,
      resolvedLabels,
      valueText,
      handleTrackDown,
      handleKeydown,
      handleLabelClick,
    }
  },
}
</script>

<style lang="less" module>
@import '@renderer/assets/styles/layout.less';

.slider {
  position: relative;
  display: block;
  box-sizing: border-box;
  width: 100%;
  max-width: 480px;
  padding: 6px 28px 0;

  &.disabled {
    opacity: .4;
    .trackArea,
    .label {
      cursor: default;
    }
  }
}

.trackArea {
  position: relative;
  display: flex;
  align-items: center;
  height: 20px;
  cursor: pointer;
  outline: none;

  &:focus-visible .thumb {
    box-shadow: 0 0 0 3px var(--color-primary-alpha-700), 0 1px 2px rgba(0, 0, 0, .15);
  }
}

.track {
  position: relative;
  width: 100%;
  height: 5px;
  border-radius: 3px;
  background-color: var(--color-primary-alpha-800);
  transition: background-color @transition-fast;
}

.trackFill {
  position: absolute;
  left: 0;
  top: 0;
  bottom: 0;
  border-radius: 3px;
  background-color: var(--color-primary);
  transition: width @transition-fast;
}

.thumb {
  position: absolute;
  top: 50%;
  width: 16px;
  height: 16px;
  margin-left: -8px;
  transform: translateY(-50%);
  box-sizing: border-box;
  border: 2px solid var(--color-primary);
  border-radius: 50%;
  background-color: var(--color-content-background);
  box-shadow: 0 1px 2px rgba(0, 0, 0, .15);
  pointer-events: none;
  transition: left @transition-fast;
}

.labels {
  position: relative;
  height: 22px;
  margin-top: 6px;
}

.label {
  position: absolute;
  top: 0;
  transform: translateX(-50%);
  height: 22px;
  line-height: 22px;
  padding: 0 4px;
  border: none;
  background: transparent;
  font-size: 12px;
  color: var(--color-font-label);
  white-space: nowrap;
  cursor: pointer;
  transition: color @transition-fast;

  &:hover {
    color: var(--color-primary);
  }
  &.active {
    color: var(--color-primary);
    font-weight: 500;
  }
  &:disabled {
    cursor: default;
  }
}

</style>
