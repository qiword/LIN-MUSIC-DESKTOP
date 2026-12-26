<template lang="pug">
transition(enter-active-class="animated slideInRight" leave-active-class="animated slideOutDown" @after-enter="handleAfterEnter" @after-leave="handleAfterLeave")
  div(v-if="isShowPlayerDetail" :class="[$style.container, { fullscreen: isFullscreen }]" @contextmenu="handleContextMenu")
    div(:class="$style.bg" :style="bgStyle")
    div(:class="$style.mask")
    div(:class="$style.head")
      button(type="button" :class="$style.headBtn" :aria-label="$t('player__hide_detail_tip')" :title="$t('player__hide_detail_tip')" @click="hide")
        svg(viewBox="0 0 24 24")
          path(d="M6 9l6 6 6-6" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round")
      div(:class="$style.headRight")
        button(type="button" :class="$style.headBtn" :aria-label="$t('min')" :title="$t('min')" @click="min")
          svg(viewBox="0 0 24 24")
            path(d="M5 12h14" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round")
        button(type="button" :class="$style.headBtn" :aria-label="isFullscreen ? $t('fullscreen_exit') : $t('max')" :title="isFullscreen ? $t('fullscreen_exit') : $t('max')" @click="max")
          svg(v-if="isFullscreen" viewBox="0 0 24 24")
            path(d="M9 4v5H4M15 4v5h5M9 20v-5H4M15 20v-5h5" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round")
          svg(v-else viewBox="0 0 24 24")
            path(d="M5 5h14v14H5z" fill="none" stroke="currentColor" stroke-width="2" stroke-linejoin="round")
        button(type="button" :class="$style.headBtn" :aria-label="$t('close')" :title="$t('close')" @click="close")
          svg(viewBox="0 0 24 24")
            path(d="M6 6l12 12M18 6L6 18" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round")
    div(:class="[$style.main, { [$style.showComment]: isShowPlayComment }]")
      div(:class="$style.left")
        img(v-if="musicInfo.pic" :class="$style.cover" :src="musicInfo.pic")
        div(v-else :class="$style.coverFallback") LX
      div(:class="$style.right")
        div(:class="$style.meta")
          h1(:class="$style.title") {{ musicInfo.name }}
          p(:class="$style.sub") {{ $t('player__music_singer') }}{{ musicInfo.singer }}
          p(v-if="musicInfo.album" :class="$style.sub") {{ $t('player__music_album') }}{{ musicInfo.album }}
        LyricPlayer(v-if="visibled")
      music-comment(v-if="visibled" :class="$style.comment" :show="isShowPlayComment" :music-info="playMusicInfo.musicInfo" @close="hideComment")
    play-bar(v-if="visibled")
    transition(enter-active-class="animated-slow fadeIn" leave-active-class="animated-slow fadeOut")
      common-audio-visualizer(v-if="appSetting['player.audioVisualization'] && visibled")
</template>


<script>
import { ref, watch, computed } from '@common/utils/vueTools'
import { isFullscreen } from '@renderer/store'
import {
  isShowPlayerDetail,
  isShowPlayComment,
  musicInfo,
  playMusicInfo,
} from '@renderer/store/player/state'
import {
  setShowPlayerDetail,
  setShowPlayComment,
  setShowPlayLrcSelectContentLrc,
} from '@renderer/store/player/action'
import LyricPlayer from './LyricPlayer.vue'
import PlayBar from './PlayBar.vue'
import MusicComment from './components/MusicComment/index.vue'
import { registerAutoHideMounse, unregisterAutoHideMounse } from './autoHideMounse'
import { appSetting } from '@renderer/store/setting'
import { closeWindow, maxWindow, minWindow, setFullScreen } from '@renderer/core/capability/window'

export default {
  name: 'CorePlayDetail',
  components: {
    LyricPlayer,
    PlayBar,
    MusicComment,
  },
  setup() {
    const visibled = ref(false)

    let clickTime = 0

    const hide = () => {
      setShowPlayerDetail(false)
    }
    const handleContextMenu = () => {
      if (window.performance.now() - clickTime > 400) {
        clickTime = window.performance.now()
        return
      }
      clickTime = 0
      hide()
    }

    const hideComment = () => {
      setShowPlayComment(false)
    }

    const handleAfterEnter = () => {
      if (isFullscreen.value) registerAutoHideMounse()

      visibled.value = true
    }

    const handleAfterLeave = () => {
      setShowPlayLrcSelectContentLrc(false)
      hideComment(false)
      visibled.value = false

      unregisterAutoHideMounse()
    }

    watch(isFullscreen, isFullscreen => {
      (isFullscreen ? registerAutoHideMounse : unregisterAutoHideMounse)()
    })

    // 沉浸页背景：当前歌曲封面（运行时加载不到时会退回纯色 + 蒙层）。
    const bgStyle = computed(() => {
      return musicInfo.pic ? { backgroundImage: `url("${musicInfo.pic}")` } : {}
    })

    return {
      appSetting,
      playMusicInfo,
      isShowPlayerDetail,
      isShowPlayComment,
      musicInfo,
      bgStyle,
      hide,
      handleContextMenu,
      hideComment,
      handleAfterEnter,
      handleAfterLeave,
      visibled,
      isFullscreen,
      fullscreenExit() {
        void setFullScreen(false).then((fullscreen) => {
          isFullscreen.value = fullscreen
        })
      },
      min() {
        minWindow()
      },
      max() {
        if (isFullscreen.value) {
          void setFullScreen(false).then((fullscreen) => {
            isFullscreen.value = fullscreen
          })
          return
        }
        maxWindow()
      },
      close() {
        closeWindow()
      },
    }
  },
}
</script>


<style lang="less" module>
@import '@renderer/assets/styles/layout.less';

.container {
  position: absolute;
  display: flex;
  flex-flow: column nowrap;
  width: 100%;
  height: 100%;
  top: 0;
  left: 0;
  background-color: #16211c;
  z-index: 10;
  overflow: hidden;
  border-radius: @radius-border;
  color: #fff;
  -webkit-app-region: no-drag;
  contain: strict;
  box-sizing: border-box;

  // 沉浸页是深色主题：只在本子树改写主题变量，复用组件（播放栏/图标/评论）自动变白字。
  --color-font: #fff;
  --color-400: rgba(255, 255, 255, .5);
  --color-450: rgba(255, 255, 255, .55);
  --color-button-font: rgba(255, 255, 255, .85);
  --color-button-background-hover: rgba(255, 255, 255, .12);
  --color-font-label: rgba(255, 255, 255, .6);
  --color-primary-light-100-alpha-800: rgba(255, 255, 255, .16);
  --color-primary-light-100-alpha-400: var(--color-primary);

  * {
    box-sizing: border-box;
  }
}

// 封面模糊背景：放大到 120% 并溢出，避免模糊后四周露底；无封面时退回深绿渐变。
.bg {
  position: absolute;
  top: -10%;
  left: -10%;
  width: 120%;
  height: 120%;
  background-color: #1d2a24;
  background-position: center;
  background-size: cover;
  background-repeat: no-repeat;
  background-image: linear-gradient(135deg, #2c4238 0%, #101814 100%);
  filter: blur(56px) brightness(.5) saturate(1.15);
  z-index: 0;
}
.mask {
  position: absolute;
  top: 0;
  left: 0;
  width: 100%;
  height: 100%;
  background-color: rgba(0, 0, 0, .26);
  z-index: 0;
}

.head {
  position: relative;
  flex: none;
  display: flex;
  align-items: center;
  justify-content: space-between;
  height: 52px;
  padding: 0 14px 0 16px;
  z-index: 3;
  // 标题栏拖动区：容器是 no-drag，这里显式恢复 drag，空白处按住可拖窗口。
  -webkit-app-region: drag;
}
.headRight {
  display: flex;
  align-items: center;
  flex-flow: row nowrap;
}
.headBtn {
  flex: none;
  width: 34px;
  height: 34px;
  padding: 7px;
  display: flex;
  align-items: center;
  justify-content: center;
  background-color: transparent;
  border: none;
  border-radius: 50%;
  color: rgba(255, 255, 255, .72);
  cursor: pointer;
  // 按钮继承到 drag 会吞掉点击，显式标回 no-drag。
  -webkit-app-region: no-drag;
  transition: background-color .2s ease;

  svg {
    width: 100%;
    height: 100%;
  }
  &:hover {
    background-color: rgba(255, 255, 255, .12);
    color: #fff;
  }
  +.headBtn {
    margin-left: 2px;
  }
}

.main {
  position: relative;
  flex: 1 1 auto;
  min-height: 0;
  display: flex;
  flex-flow: row nowrap;
  align-items: stretch;
  padding: 0 48px 0 64px;
  z-index: 1;

  &.showComment {
    .left {
      flex: 0 0 20%;
    }
    .right {
      flex-basis: 34%;
    }
    .title {
      font-size: 26px;
    }
    .comment {
      opacity: 1;
      transform: scaleX(1);
    }
  }
}
.left {
  flex: 0 0 38%;
  min-width: 0;
  display: flex;
  align-items: center;
  justify-content: center;
  padding: 6px 24px 26px 0;
}
.cover {
  width: 300px;
  height: 300px;
  object-fit: cover;
  border-radius: 8px;
  opacity: .96;
  box-shadow: 0 16px 48px rgba(0, 0, 0, .5);
}
.coverFallback {
  width: 300px;
  height: 300px;
  border-radius: 8px;
  display: flex;
  align-items: center;
  justify-content: center;
  font-size: 54px;
  font-weight: 700;
  color: rgba(255, 255, 255, .42);
  background: linear-gradient(135deg, rgba(255, 255, 255, .16) 0%, rgba(255, 255, 255, .04) 100%);
  box-shadow: 0 16px 48px rgba(0, 0, 0, .35);
}
.right {
  position: relative;
  flex: 1 1 auto;
  min-width: 0;
  min-height: 0;
  display: flex;
  flex-flow: column nowrap;
  align-items: center;
  padding: 26px 20px 0 20px;
}
.meta {
  flex: none;
  display: flex;
  flex-flow: column nowrap;
  align-items: center;
  width: 100%;
  text-align: center;
  padding-top: 8px;
}
.title {
  margin: 0;
  font-size: 36px;
  font-weight: 700;
  line-height: 1.35;
  letter-spacing: 1px;
  color: #fff;
  text-align: center;
}
.sub {
  margin: 2px 0 0 0;
  font-size: 15px;
  line-height: 1.9;
  color: rgba(255, 255, 255, .55);
  text-align: center;
}

.comment {
  position: absolute;
  right: 0;
  top: 0;
  width: 50%;
  height: 100%;
  opacity: 0;
  margin-left: 10px;
  transform: scaleX(0);
  transition: @transition-normal;
}

</style>
