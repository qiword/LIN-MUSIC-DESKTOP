<template>
  <material-popup-btn :class="$style.btnContent">
    <button :class="$style.btn" :aria-label="isMute ? $t('player__volume_muted') : `${$t('player__volume')}${Math.round(volume * 100)}%`" @wheel="handleWheel">
      <svg version="1.1" xmlns="http://www.w3.org/2000/svg" xlink="http://www.w3.org/1999/xlink" width="100%" viewBox="0 0 24 24" space="preserve">
        <use :xlink:href="icon" />
      </svg>
    </button>
    <template #content>
      <div :class="$style.setting">
        <div ref="sliderRef" :class="$style.slider" @mousedown="handleSliderMsDown" @wheel.prevent="handleWheel">
          <div :class="$style.track">
            <div :class="$style.trackFill" :style="{ height: `${Math.round(volume * 1000) / 10}%` }" />
          </div>
          <div :class="$style.thumb" :style="{ top: `${Math.round((1 - volume) * TRACK_HEIGHT - THUMB_RADIUS)}px` }" />
        </div>
        <span :class="$style.percent">{{ Math.round(volume * 100) }}%</span>
        <button
          type="button"
          :class="$style.muteBtn"
          :aria-label="isMute ? $t('player__volume_muted') : $t('player__volume_mute_label')"
          @click="handleToggleMute"
        >
          <svg version="1.1" xmlns="http://www.w3.org/2000/svg" xlink="http://www.w3.org/1999/xlink" width="100%" viewBox="0 0 24 24" space="preserve">
            <use :xlink:href="icon" />
          </svg>
        </button>
      </div>
    </template>
  </material-popup-btn>
</template>

<script setup>
import { computed, onBeforeUnmount, onMounted, ref } from '@common/utils/vueTools'
import { saveVolumeIsMute } from '@renderer/store/setting'
import { volume, isMute } from '@renderer/store/player/volume'

const TRACK_HEIGHT = 140
const THUMB_RADIUS = 8

const sliderRef = ref(null)
let dragging = false

const setVolumeFromEvent = (event) => {
  const el = sliderRef.value
  if (el == null) return
  const rect = el.getBoundingClientRect()
  if (rect.height <= 0) return
  const ratio = 1 - (event.clientY - rect.top) / rect.height
  const clamped = Math.min(1, Math.max(0, ratio))
  window.app_event.setVolume(Math.round(clamped * 100) / 100)
}
const handleSliderMsDown = (event) => {
  if (event.preventDefault) event.preventDefault()
  dragging = true
  setVolumeFromEvent(event)
}
const handleSliderMsMove = (event) => {
  if (!dragging) return
  setVolumeFromEvent(event)
}
const handleSliderMsUp = () => {
  dragging = false
}
onMounted(() => {
  document.addEventListener('mousemove', handleSliderMsMove)
  document.addEventListener('mouseup', handleSliderMsUp)
})
onBeforeUnmount(() => {
  document.removeEventListener('mousemove', handleSliderMsMove)
  document.removeEventListener('mouseup', handleSliderMsUp)
})

const handleWheel = (event) => {
  window.app_event.setVolume(Math.round(volume.value * 100 + (-event.deltaY / 100 * 2)) / 100)
}

const handleToggleMute = () => {
  saveVolumeIsMute(!isMute.value)
}

const icon = computed(() => {
  return isMute.value
    ? '#icon-volume-mute-outline'
    : volume.value == 0
      ? '#icon-volume-off-outline'
      : volume.value < 0.3
        ? '#icon-volume-low-outline'
        : volume.value < 0.7
          ? '#icon-volume-medium-outline'
          : '#icon-volume-high-outline'
})

</script>

<style lang="less" module>
@import '@renderer/assets/styles/layout.less';
.btnContent {
  flex: none;
  height: 100%;
  // 触发器按钮撑满容器高度，使图标与同排其他按钮在同一垂直中心。
  > .btn {
    height: 100%;
  }
}

.btn {
  position: relative;
  // color: var(--color-button-font);
  justify-content: center;
  align-items: center;
  transition: color @transition-normal;
  cursor: pointer;
  background-color: transparent;
  border: none;
  width: 24px;
  display: flex;
  flex-flow: column nowrap;
  padding: 0;

  svg {
    transition: opacity @transition-fast;
    opacity: 1;
    filter: drop-shadow(0 0 1px rgba(0, 0, 0, 0.2));
  }
  &:hover {
    color: var(--color-primary-dark-100);
    svg {
      opacity: 1;
    }
  }
  &:active {
    color: var(--color-primary-dark-200);
    svg {
      opacity: 1;
    }
  }
}

// 竖向音量面板：绿色轨道 + 圆形滑块 + 百分比 + 静音喇叭按钮
.setting {
  width: 64px;
  display: flex;
  flex-flow: column nowrap;
  align-items: center;
  padding: 2px 0 2px 0;
  gap: 10px;
}

.slider {
  position: relative;
  width: 24px;
  height: 140px;
  display: flex;
  justify-content: center;
  cursor: pointer;
}

.track {
  position: relative;
  width: 5px;
  height: 100%;
  border-radius: 3px;
  background-color: var(--color-primary-alpha-800);
  overflow: hidden;
}

.trackFill {
  position: absolute;
  left: 0;
  right: 0;
  bottom: 0;
  border-radius: 3px;
  background-color: var(--color-primary);
  transition: height @transition-fast;
}

.thumb {
  position: absolute;
  left: 50%;
  width: 16px;
  height: 16px;
  margin-left: -8px;
  box-sizing: border-box;
  border-radius: 50%;
  border: 2px solid var(--color-primary);
  background-color: var(--color-content-background);
  box-shadow: 0 1px 2px rgba(0, 0, 0, 0.15);
  pointer-events: none;
}

.percent {
  font-size: 18px;
  line-height: 22px;
  font-weight: 500;
  color: var(--color-font);
}

.muteBtn {
  width: 24px;
  height: 26px;
  padding: 0;
  display: flex;
  align-items: center;
  justify-content: center;
  background: transparent;
  border: none;
  color: var(--color-font);
  opacity: .85;
  cursor: pointer;
  transition: opacity @transition-fast;

  svg {
    width: 100%;
    height: 100%;
  }
  &:hover {
    opacity: 1;
  }
}

</style>
