<template>
  <div :class="$style.footer">
    <div :class="$style.row">
      <div :class="$style.footerLeft">
        <control-btns />
        <div :class="$style.timeLabel">
          <span>{{ nowPlayTimeStr }}</span>
          <span :class="$style.sep">/</span>
          <span>{{ maxPlayTimeStr }}</span>
        </div>
      </div>
      <div :class="$style.playControl">
        <div :class="$style.playBtn" :aria-label="$t('player__prev')" @click="playPrev()">
          <svg viewBox="0 0 24 24" width="100%" height="100%" preserveAspectRatio="xMidYMid meet">
            <path d="M19 20L8 12l11-8v16z" fill="currentColor" />
            <rect x="4" y="4" width="2.5" height="16" fill="currentColor" />
          </svg>
        </div>
        <div :class="[$style.playBtn, $style.playBtnPrimary]" :aria-label="isPlay ? $t('player__pause') : $t('player__play')" @click="togglePlay">
          <svg v-if="isPlay" viewBox="0 0 24 24" width="100%" height="100%" preserveAspectRatio="xMidYMid meet">
            <rect x="6" y="5" width="4" height="14" rx="1" fill="currentColor" />
            <rect x="14" y="5" width="4" height="14" rx="1" fill="currentColor" />
          </svg>
          <svg v-else viewBox="0 0 24 24" width="100%" height="100%" preserveAspectRatio="xMidYMid meet">
            <path d="M8 5v14l11-7z" fill="currentColor" />
          </svg>
        </div>
        <div :class="$style.playBtn" :aria-label="$t('player__next')" @click="playNext()">
          <svg viewBox="0 0 24 24" width="100%" height="100%" preserveAspectRatio="xMidYMid meet">
            <path d="M5 4l11 8-11 8z" fill="currentColor" />
            <rect x="18" y="4" width="2.5" height="16" fill="currentColor" />
          </svg>
        </div>
      </div>
      <div :class="$style.footerRight">
        <span :class="$style.status">{{ status }}</span>
      </div>
    </div>
    <div :class="$style.progressContainer">
      <div :class="$style.progressContent">
        <common-progress-bar
          :class-name="$style.progress"
          :progress="progress"
          :handle-transition-end="handleTransitionEnd"
          :is-active-transition="isActiveTransition"
        />
      </div>
    </div>
  </div>
</template>

<script setup>
import { playNext, playPrev, togglePlay } from '@renderer/core/player'
import { status, isPlay } from '@renderer/store/player/state'
import usePlayProgress from '@renderer/utils/compositions/usePlayProgress'

import ControlBtns from './components/ControlBtns.vue'

const {
  nowPlayTimeStr,
  maxPlayTimeStr,
  progress,
  isActiveTransition,
  handleTransitionEnd,
} = usePlayProgress()

</script>

<style lang="less" module>
@import '@renderer/assets/styles/layout.less';

.footer {
  position: relative;
  flex: none;
  display: flex;
  flex-flow: column nowrap;
  height: 88px;
  overflow: hidden;
  color: rgba(255, 255, 255, .82);
}

.row {
  flex: 1 1 auto;
  min-height: 0;
  display: flex;
  flex-flow: row nowrap;
  align-items: center;
  padding: 0 24px;
}

.footerLeft {
  flex: 1 1 0;
  min-width: 0;
  display: flex;
  flex-flow: row nowrap;
  align-items: center;
  overflow: hidden;
}
.timeLabel {
  flex: none;
  display: flex;
  align-items: center;
  margin-left: 16px;
  font-size: 13px;
  color: rgba(255, 255, 255, .62);
  white-space: nowrap;
}
.sep {
  margin: 0 4px;
}

.playControl {
  flex: none;
  display: flex;
  flex-flow: row nowrap;
  align-items: center;
  justify-content: center;
  color: var(--color-button-font);
}
.playBtn {
  flex: none;
  width: 28px;
  height: 28px;
  padding: 0;
  cursor: pointer;
  color: var(--color-button-font);
  transition: opacity .2s ease;
  opacity: 1;

  +.playBtn {
    margin-left: 16px;
  }
  svg {
    fill: currentColor;
    filter: drop-shadow(0 0 1px rgba(0, 0, 0, .2));
  }
  &:hover {
    opacity: .8;
  }
  &:active {
    opacity: .6;
  }
}
// 中央播放/暂停：对齐主播放栏（绿色实心圆 + 白色图标）。
.playBtnPrimary {
  width: 46px;
  height: 46px;
  border-radius: 50%;
  background-color: var(--color-primary);
  color: #fff;
  display: flex;
  align-items: center;
  justify-content: center;
  box-shadow: none;
  svg {
    width: 60%;
    height: 60%;
    fill: #fff;
    filter: none;
  }
  &:hover {
    background-color: var(--color-primary-dark-100);
    opacity: .9;
  }
}

.footerRight {
  flex: 1 1 0;
  min-width: 0;
  display: flex;
  align-items: center;
  justify-content: flex-end;
  overflow: hidden;
}
.status {
  font-size: 13px;
  color: rgba(255, 255, 255, .55);
}

// 底部边缘的细进度条：整条横跨窗口底边，填充为主题色。
.progressContainer {
  position: relative;
  flex: none;
  height: 18px;
}
.progressContent {
  position: relative;
  height: 100%;
  width: 100%;
  .progress {
    position: absolute;
    left: 0;
    bottom: 2px;
    width: 100%;
    height: 3px;
    border-radius: 0;
  }
}

</style>
